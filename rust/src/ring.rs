//! PC to game: pictures, many per second. The other side is `Screen.lua`.
//!
//! The game reads the files of the ring one after the other. Every name has two hidden files: we write into the one
//! without a name and then give it the name. So the game never meets a file that is open for writing.

use crate::lock;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const RING: usize = 80 << 20; // bytes, also in Screen.lua
const FEWEST: usize = 20;
const SMALLEST: usize = 64;
const LARGEST: usize = 2048;

const AHEAD: usize = 3; // files that always get the newest picture
const FURTHER: usize = 12; // files behind them that must not be very old, in case that we are late. Each costs one write per round.
const OLD: u64 = 30; // pictures
const IDLE: Duration = Duration::from_secs(1);

/// Sides of the file and number of files for a picture of this size
pub fn size(width: usize, height: usize) -> (usize, usize, usize) {
    let side = |length: usize| length.next_power_of_two().max(SMALLEST);
    let (w, h) = (side(width), side(height));
    (w, h, RING.div_ceil(w * h * 4).max(FEWEST))
}

fn name(folder: &Path, i: usize, end: &str) -> PathBuf {
    folder.join(format!("p{:04}.{end}", i + 1))
}

/// What the ring has done so far
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RingStats {
    pub written: u64,
    /// The game was reading the file at that moment.
    pub refused: u64,
    /// So much earlier than we see it, the game takes the next file.
    pub late_ms: f32,
}

struct State {
    picture: Arc<Vec<u8>>, // the whole file
    frame: u64, // number of that picture
    first: u64, // those before it belong to something else
    renewed: bool, // and there are such
    count: Option<u16>, // what the game asked for last
    since: Instant,
    pace: f32, // seconds between two pictures of the game
    late: f32,
    lates: VecDeque<f32>,
    refusal: Option<(u16, Instant)>,
    has: Vec<u64>, // file -> number of its picture
    tried: Vec<u64>, // file -> number of the picture that was refused
    stats: RingStats,
}

struct Shared {
    folder: PathBuf,
    size: (usize, usize),
    files: usize,
    state: Mutex<State>,
    news: Condvar,
    stop: AtomicBool,
}

/// Keeps the next files of the ring up to date, in its own thread.
pub struct Ring {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn wrong(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text)
}

fn head(w: usize, h: usize) -> [u8; 18] {
    let (w, h) = ((w as u16).to_le_bytes(), (h as u16).to_le_bytes());
    [0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, w[0], w[1], h[0], h[1], 32, 8]
}

impl Ring {
    /// Makes the files, about 160 MB. WoW only knows them after a restart.
    pub fn setup(folder: &Path, width: usize, height: usize) -> io::Result<()> {
        if width == 0 || height == 0 || width > LARGEST || height > LARGEST {
            return Err(wrong("A picture needs sides from 1 to 2048."));
        }
        let (w, h, files) = size(width, height);
        let length = (18 + w * h * 4) as u64;
        for i in 0..files {
            for end in ["a", "b"] {
                let file = name(folder, i, end);
                if fs::metadata(&file).is_ok_and(|found| found.len() == length) {
                    continue;
                }
                let mut file = File::create(file)?;
                file.write_all(&head(w, h))?;
                file.set_len(length)?;
            }
            if !name(folder, i, "tga").exists() {
                fs::hard_link(name(folder, i, "a"), name(folder, i, "tga"))?;
            }
        }
        Ok(())
    }

    /// Is everything there that [`Ring::setup`] makes?
    pub fn ready(folder: &Path, width: usize, height: usize) -> bool {
        let (w, h, files) = size(width, height);
        (0..files).all(|i| fs::metadata(name(folder, i, "tga")).is_ok_and(|found| found.len() == (18 + w * h * 4) as u64))
    }

    pub fn open(folder: &Path, width: usize, height: usize) -> io::Result<Ring> {
        if !Self::ready(folder, width, height) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "The files for the pictures are missing."));
        }
        let (w, h, files) = size(width, height);
        let mut empty = head(w, h).to_vec();
        empty.resize(18 + w * h * 4, 255);
        let mut spare = Vec::new();
        for i in 0..files {
            spare.push(usize::from(names(&name(folder, i, "a"))? > 1));
        }
        let state = State {
            picture: Arc::new(empty), frame: 0, first: 1, renewed: false, count: None, since: Instant::now(), pace: 1.0 / 60.0, late: 0.03, lates: VecDeque::new(),
            refusal: None, has: vec![0; files], tried: vec![0; files], stats: RingStats { late_ms: 30.0, ..RingStats::default() },
        };
        let shared = Arc::new(Shared { folder: folder.into(), size: (width, height), files, state: Mutex::new(state), news: Condvar::new(), stop: AtomicBool::new(false) });
        let own = shared.clone();
        let thread = std::thread::Builder::new().name("gnomelink pictures".into()).spawn(move || own.run(spare))?;
        Ok(Ring { shared, thread: Some(thread) })
    }

    /// The newest picture: B, G, R and one unused byte per pixel, top row first.
    pub fn put(&self, pixels: &[u8]) {
        let (width, height) = self.shared.size;
        assert_eq!(pixels.len(), width * height * 4, "size of the picture");
        let (w, h, _) = size(width, height);
        let last = lock(&self.shared.state).picture.clone();
        let mut next = Vec::with_capacity(last.len());
        next.extend(head(w, h));
        next.resize(18 + (h - height) * w * 4, 255);
        for row in pixels.chunks_exact(width * 4).rev() {
            next.extend(row);
            next.resize(next.len() + (w - width) * 4, 255);
        }
        next[18..].iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha = 255);
        let mut state = lock(&self.shared.state);
        if next != *last || state.frame == 0 {
            state.picture = Arc::new(next);
            state.frame += 1;
            drop(state);
            self.shared.news.notify_one();
        }
    }

    /// The next picture shows something else, maybe in another size. Those before must not come back, not even for a moment.
    pub fn renew(&self) {
        let mut state = lock(&self.shared.state);
        (state.first, state.renewed) = (state.frame + 1, true);
    }

    /// The number of the picture in the line
    pub fn heard(&self, count: u16) {
        let mut guard = lock(&self.shared.state);
        let state = &mut *guard;
        if state.count == Some(count) {
            return;
        }
        let now = Instant::now();
        if let Some(before) = state.count {
            let (step, took) = (count.wrapping_sub(before), (now - state.since).as_secs_f32());
            if step < 10 && took < 0.3 {
                state.pace += ((took / step as f32).clamp(0.004, 0.2) - state.pace) * 0.1;
            }
        }
        if let Some((_, at)) = state.refusal.filter(|(wanted, _)| *wanted == count) {
            // The game read this file at `at`, and only now we see that it asked for it.
            state.lates.push_back((now - at).as_secs_f32().min(0.1));
            if state.lates.len() > 15 {
                state.lates.pop_front();
            }
            let mut sorted: Vec<f32> = state.lates.iter().copied().collect();
            sorted.sort_by(f32::total_cmp);
            state.late = sorted[sorted.len() / 2];
            state.stats.late_ms = state.late * 1000.0;
            state.refusal = None;
        }
        (state.count, state.since) = (Some(count), now);
        drop(guard);
        self.shared.news.notify_one();
    }

    pub fn stats(&self) -> RingStats {
        lock(&self.shared.state).stats
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        self.shared.stop.store(true, SeqCst);
        self.shared.news.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl State {
    /// Which file needs the newest picture most? The farthest comes first: along the ring pictures then only get newer.
    /// Returns its place, and the count at which the game takes it.
    fn next(&self, files: usize, passed: Duration) -> Option<(usize, u16)> {
        let count = self.count?;
        if passed > IDLE || self.frame == 0 {
            return None;
        }
        let gone = (((passed.as_secs_f32() + self.late) / self.pace) as usize).min(AHEAD);
        let place = |n: usize| (count as usize + gone + n) % files;
        // If the farthest one was refused, the nearer ones must wait for the next picture too.
        let near = (1..=AHEAD).rev().find(|n| self.has[place(*n)] < self.frame).filter(|n| self.tried[place(*n)] < self.frame);
        // Pictures of something else must go everywhere: after a change the game may skip many files at once. Without one this would only cost time.
        let end = if self.renewed { files - AHEAD } else { AHEAD + FURTHER + 1 };
        let far = || (AHEAD + 1..end).find(|n| {
            let has = self.has[place(*n)];
            has < self.frame && (has < self.first || *n <= AHEAD + FURTHER && self.frame - has > OLD) && self.tried[place(*n)] < self.frame
        });
        near.or_else(far).map(|n| (place(n), count.wrapping_add((gone + n) as u16)))
    }
}

impl Shared {
    fn run(&self, mut spare: Vec<usize>) {
        while !self.stop.load(SeqCst) {
            let mut state = lock(&self.state);
            let Some((i, count)) = state.next(self.files, state.since.elapsed()) else {
                drop(self.news.wait_timeout(state, Duration::from_millis(20)));
                continue;
            };
            let (picture, frame) = (state.picture.clone(), state.frame);
            state.tried[i] = frame;
            drop(state);
            let hidden = name(&self.folder, i, ["a", "b"][spare[i]]);
            // Closed before it gets the name
            let done = OpenOptions::new().write(true).open(&hidden).and_then(|mut file| file.write_all(&picture)).is_ok()
                && relink(&hidden, &name(&self.folder, i, "tga")).is_ok();
            let mut state = lock(&self.state);
            if done {
                spare[i] = 1 - spare[i];
                state.has[i] = frame;
                state.stats.written += 1;
            } else {
                state.stats.refused += 1;
                state.refusal = Some((count, Instant::now()));
            }
        }
    }
}

/// How many names does this file have?
fn names(file: &Path) -> io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    let file = File::open(file)?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.nNumberOfLinks)
}

/// `name` leads to the file `source` from now on, in one step. Fails while someone reads the old file.
fn relink(source: &Path, name: &Path) -> io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Wdk::Storage::FileSystem::{FileLinkInformation, NtSetInformationFile, FILE_LINK_INFORMATION};
    let file = OpenOptions::new().access_mode(0x100100).open(source)?; // SYNCHRONIZE and FILE_WRITE_ATTRIBUTES
    let target: Vec<u16> = r"\??\".encode_utf16().chain(std::path::absolute(name)?.as_os_str().encode_wide()).collect();
    let start = std::mem::offset_of!(FILE_LINK_INFORMATION, FileName);
    let bytes = start + target.len() * 2;
    let mut buffer = vec![0u64; bytes.div_ceil(8) + 1];
    let result = unsafe {
        let info = buffer.as_mut_ptr().cast::<FILE_LINK_INFORMATION>();
        (*info).Anonymous.ReplaceIfExists = true;
        (*info).FileNameLength = target.len() as u32 * 2;
        std::ptr::copy_nonoverlapping(target.as_ptr(), info.cast::<u8>().add(start).cast(), target.len());
        NtSetInformationFile(file.as_raw_handle(), &mut std::mem::zeroed(), info.cast(), bytes as u32, FileLinkInformation)
    };
    if result == 0 { Ok(()) } else { Err(io::Error::other(format!("NtSetInformationFile {result:#x}"))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// New pictures and requests of the game come between any two writes, some files are refused.
    /// The game must still never find an older picture behind a newer one, unless it runs away from us.
    #[test]
    fn pictures_only_get_newer_along_the_ring() {
        const FILES: usize = 20;
        let mut state = State {
            picture: Arc::default(), frame: 1, first: 1, renewed: false, count: Some(0), since: Instant::now(), pace: 1.0, late: 0.0, lates: VecDeque::new(),
            refusal: None, has: vec![0; FILES], tried: vec![0; FILES], stats: RingStats::default(),
        };
        let (mut random, mut last, mut taken, mut lead) = (1u32, 0, 0, 0);
        for step in 0..20000 {
            random = random.wrapping_mul(1103515245).wrapping_add(12345);
            let dice = random >> 16 & 31;
            if dice < 6 {
                state.frame += 1;
            }
            let count = state.count.unwrap() as usize + 1;
            if state.has[(count + AHEAD - 1) % FILES] == state.frame {
                lead = AHEAD;
            }
            if dice > 25 && lead > 0 {
                lead -= 1;
                state.count = Some((count % (FILES * 100)) as u16);
                let has = state.has[count % FILES];
                assert!(has >= last, "step {step}: {has} after {last}");
                (last, taken) = (has, taken + 1);
            }
            if let Some((i, _)) = state.next(FILES, Duration::ZERO) {
                state.tried[i] = state.frame;
                if dice != 7 {
                    state.has[i] = state.frame;
                }
            }
        }
        assert!(taken > 2000 && last + 20 > state.frame, "{taken} {last} {}", state.frame);
    }

    /// If the first picture of something new stands still, the files behind the nearest ones would keep the old thing. Only the last ones do, the game may be reading them.
    #[test]
    fn nothing_old_is_left_after_a_change() {
        const FILES: usize = 40;
        let ahead = |first: u64| {
            let mut state = State {
                picture: Arc::default(), frame: 101, first, renewed: first > 1, count: Some(0), since: Instant::now(), pace: 1.0, late: 0.0, lates: VecDeque::new(),
                refusal: None, has: vec![100; FILES], tried: vec![100; FILES], stats: RingStats::default(),
            };
            while let Some((i, _)) = state.next(FILES, Duration::ZERO) {
                (state.tried[i], state.has[i]) = (101, 101);
            }
            (1..FILES).take_while(|i| state.has[*i] == 101).count()
        };
        assert_eq!((ahead(1), ahead(101)), (AHEAD, FILES - AHEAD - 1));
    }
}
