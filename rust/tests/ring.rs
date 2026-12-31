mod common;
use common::Wow;
use gnomelink::line::{decode, Reader};
use gnomelink::ring::Ring;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::time::{Duration, Instant};

const W: usize = 256;
const H: usize = 384;
const AT: (i32, i32) = (0, 100); // where the fake game shows the picture

/// A picture with its number in the first and in the last pixel
fn picture(number: u32) -> Vec<u8> {
    let mut out = vec![90; W * H * 4];
    let color = number.to_le_bytes();
    out[..3].copy_from_slice(&color[..3]);
    out[(W * H - 1) * 4..][..3].copy_from_slice(&color[..3]);
    out
}

/// The number of the picture that the game shows. Fails if it is damaged or upside down.
fn shown(wow: &Wow) -> Option<u32> {
    let read = |x, y| {
        let dot = wow.grab(AT.0 + x, AT.1 + y, 1, 1, Some(AT));
        u32::from_le_bytes(dot.try_into().unwrap())
    };
    wow.get::<Option<usize>>("front()")?;
    let (first, last) = (read(0, 0), read(W as i32 - 1, H as i32 - 1));
    assert_eq!(first, last, "damaged picture");
    assert_eq!(read(1, 0), 0x5A5A5A);
    Some(first)
}

struct Plan {
    seconds: f32,
    /// The game stands still for 40 ms and the program for 100 ms, every 400 ms
    stalls: bool,
}

/// Ends the thread with the pictures, also when a check fails
struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, SeqCst);
    }
}

/// Lets the game run with 144 pictures per second and returns the numbers it showed.
fn play(wow: &Wow, ring: &Ring, next: &AtomicU32, plan: Plan) -> Vec<u32> {
    let stop = AtomicBool::new(false);
    let mut seen = Vec::new();
    std::thread::scope(|scope| {
        let _stop = Stop(&stop);
        scope.spawn(|| {
            let start = Instant::now();
            for i in 1.. {
                if stop.load(SeqCst) {
                    return;
                }
                ring.put(&picture(next.fetch_add(1, SeqCst) + 1));
                std::thread::sleep((start + Duration::from_secs_f32(i as f32 / 60.0)).saturating_duration_since(Instant::now()));
            }
        });
        let (start, mut last, mut reader) = (Instant::now(), Instant::now(), Reader::default());
        let mut late: VecDeque<(Instant, u16)> = VecDeque::new(); // the program sees the screen 20 ms later
        let mut frame = 0;
        while start.elapsed().as_secs_f32() < plan.seconds {
            frame += 1;
            if plan.stalls && frame % 58 == 0 {
                std::thread::sleep(Duration::from_millis(40));
            }
            wow.step(last.elapsed().as_secs_f64());
            last = Instant::now();
            if let Some(number) = shown(wow) {
                seen.push(number);
            }
            let line = decode(&wow.row(0, 1920), b"TEST").unwrap();
            reader.add(&line);
            late.push_back((last + Duration::from_millis(20), line.picture));
            let hold = plan.stalls && frame % 58 > 28 && frame % 58 < 43; // the program sleeps
            while !hold && late.front().is_some_and(|(at, _)| *at <= Instant::now()) {
                ring.heard(late.pop_front().unwrap().1);
            }
            std::thread::sleep(Duration::from_secs_f32(1.0 / 144.0).saturating_sub(last.elapsed()));
        }
    });
    seen
}

fn game(folder: &Path) -> Wow {
    let wow = Wow::new(folder);
    wow.lua.load("saved = {}").exec().unwrap();
    open(&wow);
    wow
}

/// The addon starts, as after a reload.
fn open(wow: &Wow) {
    let ns = wow.addon("Test");
    wow.run(&ns, "if link then link:SetShown(false) screen:Stop() end
        link = ns.GnomeLink.New('TEST', { data = 'Test_Data', saved = saved })
        screen = link:Screen(CreateFrame('Frame', nil, UIParent), { width = 256, height = 384, rate = 60 }) screen:Start()");
}

/// How far the pictures went back, for each time they did
fn jumps(seen: &[u32]) -> Vec<u32> {
    seen.windows(2).filter(|two| two[1] < two[0]).map(|two| two[0] - two[1]).collect()
}

fn different(seen: &[u32]) -> usize {
    let mut all = seen.to_vec();
    all.sort();
    all.dedup();
    all.len()
}

#[test]
fn pictures_flow_in_order() {
    let home = tempfile::tempdir().unwrap();
    Ring::setup(home.path(), 256, 384).unwrap();
    let (wow, ring) = (game(home.path()), Ring::open(home.path(), 256, 384).unwrap());
    let seen = play(&wow, &ring, &AtomicU32::new(0), Plan { seconds: 4.0, stalls: false });
    println!("{} different, back {:?}, {:?}, {:?}", different(&seen), jumps(&seen), ring.stats(), wow.get::<Vec<f64>>("(function() local s = screen:Stats() return { s.asked, s.shown, s.stale, s.lost } end)()"));
    let back = jumps(&seen); // a busy PC may cost a moment
    assert!(back.len() <= 2 && back.iter().all(|jump| *jump < 25), "{back:?}");
    assert!(different(&seen) > 170, "{}", different(&seen));
}

#[test]
fn stalls_do_not_bring_old_pictures() {
    let home = tempfile::tempdir().unwrap();
    Ring::setup(home.path(), 256, 384).unwrap();
    let (wow, ring) = (game(home.path()), Ring::open(home.path(), 256, 384).unwrap());
    let seen = play(&wow, &ring, &AtomicU32::new(0), Plan { seconds: 6.0, stalls: true });
    println!("{} different, back {:?}, {:?}", different(&seen), jumps(&seen), ring.stats());
    // It cannot be perfect then, but nobody should see a picture from three seconds ago.
    assert!(jumps(&seen).iter().all(|jump| *jump < 25), "{:?}", jumps(&seen));
}

#[test]
fn pictures_from_before_a_crash_stay_away() {
    let home = tempfile::tempdir().unwrap();
    Ring::setup(home.path(), 256, 384).unwrap();
    let (wow, ring, next) = (game(home.path()), Ring::open(home.path(), 256, 384).unwrap(), AtomicU32::new(0));
    play(&wow, &ring, &next, Plan { seconds: 1.5, stalls: false });
    let before = next.load(SeqCst);
    wow.lua.load("saved = {}").exec().unwrap(); // the counter is lost, but the game still has the pictures
    open(&wow);
    let seen = play(&wow, &ring, &next, Plan { seconds: 2.0, stalls: false });
    assert!(wow.get::<i32>("screen:Stats().stale") > 20, "the test must meet old pictures");
    assert!(seen.iter().all(|n| *n >= before), "{:?} but the crash was at {before}", seen.iter().min());
    assert!(different(&seen) > 60);
}

#[test]
fn a_still_picture_costs_nothing() {
    let home = tempfile::tempdir().unwrap();
    Ring::setup(home.path(), 1024, 1024).unwrap(); // 20 names
    let ring = Ring::open(home.path(), 1000, 700).unwrap();
    let mut count = 0;
    let mut round = |pictures: bool| {
        for _ in 0..60 {
            if pictures {
                ring.put(&vec![7; 1000 * 700 * 4]);
            }
            count += 1;
            ring.heard(count);
            std::thread::sleep(Duration::from_millis(10));
        }
        ring.stats().written
    };
    let first = round(true);
    assert!(first >= 20, "{first}");
    assert_eq!(round(true), first);
    // The game does not ask any more, but the pictures go on.
    std::thread::sleep(Duration::from_millis(1100));
    ring.put(&vec![8; 1000 * 700 * 4]);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(ring.stats().written, first);
}

#[test]
fn sizes() {
    let home = tempfile::tempdir().unwrap();
    assert!(Ring::open(home.path(), 256, 384).is_err());
    assert!(Ring::setup(home.path(), 0, 384).is_err());
    assert!(Ring::setup(home.path(), 4096, 384).is_err());
    assert_eq!((gnomelink::ring::size(256, 384), gnomelink::ring::size(1, 65)), ((256, 512, 160), (64, 128, 2560)));
    assert_eq!(gnomelink::ring::size(2048, 2048).2, 20);
}

#[test]
fn a_part_of_the_picture() {
    let home = tempfile::tempdir().unwrap();
    let wow = game(home.path());
    wow.lua.load("local M = getmetatable(UIParent).__index function M.SetTexCoord(_, ...) corners = { ... } end").exec().unwrap();
    let corners = |code: &str| {
        wow.lua.load(format!("{code} step(0.02) step(0.02)")).exec().unwrap();
        wow.get::<Vec<f64>>("corners")
    };
    assert_eq!(corners(""), [0.0, 0.0, 0.0, 0.75, 1.0, 0.0, 1.0, 0.75]);
    assert_eq!(corners("screen:SetPart(128, 256)"), [0.0, 0.0, 0.0, 0.5, 0.5, 0.0, 0.5, 0.5]);
    // Upper left, lower left, upper right, lower right: to the right in the game is down in the file.
    assert_eq!(corners("screen:SetPart(384, 128, true)"), [0.0, 0.0, 0.5, 0.0, 0.0, 0.75, 0.5, 0.75]);
}
