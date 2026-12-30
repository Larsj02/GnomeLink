//! Gives the bench addon its jobs and watches the screen meanwhile.

use gnomelink::eye::{Eye, Game};
use gnomelink::{checksum, Config, Link, Status};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 384;
pub const TOP: i32 = 60; // as in Bench.lua
const FPS: f64 = 59.826; // of a Nintendo DS

#[derive(Clone, Debug)]
pub struct Job {
    pub secs: f32,
    /// Pictures per second that the game asks for, 0 for none
    pub rate: f32,
    pub scale: i32,
    /// Instead of moving pictures one that stands still, compared pixel by pixel
    pub still: bool,
    /// Checks every picture from top to bottom. That needs looks of its own, so the times are worse.
    pub whole: bool,
}

type Sight = (Instant, Option<(u32, u16)>);

/// Looks for the link, and at the stamp on top of the picture at the same time: every look costs a refresh of the monitor.
struct Both<E> {
    eye: E,
    scale: Arc<AtomicI32>, // 0: only for the link
    seen: Arc<Mutex<Vec<Sight>>>,
}

impl<E: Eye> Eye for Both<E> {
    fn games(&mut self) -> Vec<Game> {
        self.eye.games()
    }
    fn grab(&mut self, game: &Game, x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
        let scale = self.scale.load(SeqCst);
        if h != 1 || scale == 0 {
            return self.eye.grab(game, x, y, w, h);
        }
        let height = TOP + 4 * scale - y + 1;
        let mut area = self.eye.grab(game, x, y, w, height)?;
        let row = w as usize * 4;
        let stamp = read_stamp(&area[(height - 1) as usize * row..], scale as usize, 10);
        self.seen.lock().unwrap().push((Instant::now(), stamp));
        area.truncate(row);
        Some(area)
    }
}

#[derive(Default)]
struct Desk {
    next: Option<Value>,
    result: Option<Value>,
}

/// Bytes that the drive of the game really wrote so far
fn disk(letter: char) -> i64 {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    let mut out = [0i64; 32];
    let Ok(drive) = std::fs::OpenOptions::new().access_mode(0).share_mode(3).open(format!(r"\\.\{letter}:")) else { return 0 };
    let mut size = 0;
    unsafe {
        windows_sys::Win32::System::IO::DeviceIoControl(drive.as_raw_handle(), 0x70020, std::ptr::null(), 0, out.as_mut_ptr().cast(), 256, &mut size, std::ptr::null_mut())
    };
    out[1]
}

/// The number of the picture and the button, as colored fields along the top, and down the whole left edge:
/// there a torn picture has a wrong checksum.
fn stamp(picture: &mut [u8], frame: u32, button: u16) {
    let mut bytes = vec![0xA9];
    bytes.extend(frame.to_be_bytes());
    bytes.extend(button.to_be_bytes());
    bytes.extend(checksum(&bytes).to_be_bytes());
    for bit in 0..72 {
        let (field, color) = (bit / 3, 2 - bit % 3);
        let on = bytes[bit / 8] >> (7 - bit % 8) & 1;
        for y in field * 16..field * 16 + 16 {
            for x in 0..8 {
                picture[(y * WIDTH + x) * 4 + color] = on * 255;
            }
        }
        for y in 0..8 {
            for x in field * 10..field * 10 + 10 {
                picture[(y * WIDTH + x) * 4 + color] = on * 255;
            }
        }
    }
}

/// `field` is the length of one colored field in pixels of the picture.
fn read_stamp(line: &[u8], scale: usize, field: usize) -> Option<(u32, u16)> {
    let mut bytes = [0u8; 9];
    for bit in 0..72 {
        let at = (bit / 3 * field + field / 2) * scale * 4 + 2 - bit % 3;
        bytes[bit / 8] |= u8::from(line[at] > 128) << (7 - bit % 8);
    }
    let good = bytes[0] == 0xA9 && checksum(&bytes[..7]).to_be_bytes() == bytes[7..];
    good.then(|| (u32::from_be_bytes(bytes[1..5].try_into().unwrap()), u16::from_be_bytes([bytes[5], bytes[6]])))
}

fn moving(frame: u32) -> Vec<u8> {
    let bar = 8 + frame as usize * 3 % (WIDTH - 24);
    let mut out = Vec::with_capacity(WIDTH * HEIGHT * 4);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            out.extend(if x >= bar && x < bar + 16 { [255; 4] } else { [x as u8, (y / 2) as u8, 0, 0] });
        }
    }
    out
}

/// Colored fields, and a chessboard of single pixels in the middle
fn pattern() -> Vec<u8> {
    let mut out = Vec::with_capacity(WIDTH * HEIGHT * 4);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let field = ((y / 8 * 32 + x / 8) as u32).wrapping_mul(2654435761).to_be_bytes();
            out.extend(if (100..200).contains(&y) { [((x + y) % 2 * 255) as u8; 4] } else { field });
        }
    }
    out
}

fn percent(values: &mut [f32], p: usize) -> f32 {
    values.sort_by(f32::total_cmp);
    values.get((values.len() * p / 100).min(values.len().saturating_sub(1))).copied().unwrap_or(-1.0)
}

/// Runs all jobs and hands over one result after the other. Waits up to `patience` for the game.
pub fn run(config: Config, line: impl Eye + 'static, mut eye: impl Eye, jobs: &[Job], patience: Duration, mut show: impl FnMut(Value)) -> Result<(), String> {
    let desk = Arc::new(Mutex::new(Desk::default()));
    let own = desk.clone();
    let letter = config.game.to_string_lossy().chars().next().unwrap_or('C');
    let (scale, seen) = (Arc::new(AtomicI32::new(0)), Arc::new(Mutex::new(Vec::new())));
    let both = Both { eye: line, scale: scale.clone(), seen: seen.clone() };
    let link = Link::with_eye(config, both, move |ask| {
        let mut desk = own.lock().unwrap();
        if !ask.data["id"].is_null() {
            desk.result = Some(ask.data.clone());
        }
        let next = desk.next.take().unwrap_or(json!({}));
        drop(desk);
        ask.done(&next);
    }).map_err(|problem| problem.to_string())?;
    let (start, mut status) = (Instant::now(), None);
    while link.status() != Status::Connected {
        if status != Some(link.status()) {
            status = Some(link.status());
            println!("{:?}", link.status());
        }
        if start.elapsed() > patience {
            return Err(format!("no connection: {:?}", link.status()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    for (i, job) in jobs.iter().enumerate() {
        scale.store(if job.rate > 0.0 && !job.whole && !job.still { job.scale } else { 0 }, SeqCst);
        show(measure(&link, &mut eye, &desk, i + 1, job, letter, &seen)?);
    }
    Ok(())
}

fn measure(link: &Link, eye: &mut impl Eye, desk: &Mutex<Desk>, id: usize, job: &Job, letter: char, sights: &Mutex<Vec<Sight>>) -> Result<Value, String> {
    let game = eye.games().into_iter().find(|game| !game.minimized).ok_or("no game")?;
    let scale = job.scale as usize;
    if job.still {
        link.picture(&pattern());
    }
    {
        let mut desk = desk.lock().unwrap();
        desk.result = None;
        sights.lock().unwrap().clear();
        desk.next = Some(json!({"id": id, "secs": job.secs, "rate": job.rate, "scale": job.scale}));
    }
    let (asked, stats, mut before) = (Instant::now(), link.picture_stats(), 0);
    let mut born: HashMap<u32, Instant> = HashMap::new();
    let (mut frame, mut begin): (u32, Option<Instant>) = (0, None);
    let (mut buttons, mut button): (HashMap<u16, Instant>, u16) = (HashMap::new(), 0);
    let mut seen: Vec<(Instant, u32)> = Vec::new();
    let (mut ages, mut delays, mut damaged, mut unclear, mut looks, mut exact) = (Vec::new(), Vec::new(), 0, 0, 0, None);
    let game_result = loop {
        if let Some(result) = desk.lock().unwrap().result.take() {
            break result;
        }
        if asked.elapsed().as_secs_f32() > job.secs + 40.0 {
            return Err(format!("the game does not answer: {:?}", link.status()));
        }
        let state = link.state();
        let now = Instant::now();
        if state.first() != Some(&1) {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        let begin = *begin.get_or_insert_with(|| {
            before = disk(letter);
            now
        });
        if state[1] != button {
            button = state[1];
            buttons.insert(button, now);
        }
        let due = (now - begin).as_secs_f64() * FPS;
        if job.rate > 0.0 && !job.still && due as u32 >= frame {
            frame = due as u32 + 1;
            let mut picture = moving(frame);
            stamp(&mut picture, frame, button);
            link.picture(&picture);
            born.insert(frame, now);
        }
        if job.still && exact.is_none() && now - begin > Duration::from_millis(1500) {
            if let Some(shot) = eye.grab(&game, 0, TOP, (WIDTH * scale) as i32, (HEIGHT * scale) as i32) {
                let wanted = pattern();
                let same = (0..WIDTH * HEIGHT * scale * scale).filter(|i| {
                    let (x, y) = (i % (WIDTH * scale) / scale, i / (WIDTH * scale) / scale);
                    shot[i * 4..i * 4 + 3] == wanted[(y * WIDTH + x) * 4..][..3]
                }).count();
                exact = Some(same as f32 / (WIDTH * HEIGHT * scale * scale) as f32);
            }
        }
        let mut new = std::mem::take(&mut *sights.lock().unwrap());
        if job.whole {
            let column = eye.grab(&game, 2 * job.scale, TOP, 1, (HEIGHT * scale) as i32);
            new.push((Instant::now(), column.and_then(|column| read_stamp(&column, scale, 16))));
        }
        for (at, stamp) in new {
            looks += 1;
            // At the end the picture is gone before we know it. So only what lies between two good ones counts.
            if stamp.is_some() {
                damaged += std::mem::take(&mut unclear);
            }
            match stamp {
                Some((number, pressed)) if born.contains_key(&number) && seen.last().is_none_or(|(_, last)| *last != number) => {
                    seen.push((at, number));
                    ages.push((at - born[&number]).as_secs_f32() * 1000.0);
                    if let Some(first) = buttons.remove(&pressed) {
                        delays.push((at - first).as_secs_f32() * 1000.0);
                    }
                }
                None if !seen.is_empty() => unclear += 1,
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let took = begin.map_or(0.0, |begin| begin.elapsed().as_secs_f32());
    let mut out = json!({"job": format!("{job:?}"), "game": game_result, "disk_mb_s": (disk(letter) - before) as f32 / took / 1e6});
    if let Some(exact) = exact {
        out["exact"] = json!(exact);
    }
    if seen.len() > 1 {
        let span = (seen[seen.len() - 1].0 - seen[0].0).as_secs_f32();
        let mut gaps: Vec<f32> = seen.windows(2).map(|two| (two[1].0 - two[0].0).as_secs_f32() * 1000.0).collect();
        let now = link.picture_stats();
        out["pictures"] = json!({
            "new_per_s": (seen.len() - 1) as f32 / span,
            "backwards": seen.windows(2).filter(|two| two[1].1 < two[0].1).count(),
            "seen": seen.len(), "damaged": damaged, "looks_per_s": looks as f32 / took,
            "button_ms": [percent(&mut delays, 50), percent(&mut delays, 95)], "buttons": delays.len(),
            "age_ms": [percent(&mut ages, 50), percent(&mut ages, 95)],
            "gap_ms": [percent(&mut gaps, 50), percent(&mut gaps, 95), percent(&mut gaps, 99), percent(&mut gaps, 100)],
            "written_per_s": (now.written - stats.written) as f32 / took, "refused": now.refused - stats.refused, "late_ms": now.late_ms,
        });
    }
    Ok(out)
}
