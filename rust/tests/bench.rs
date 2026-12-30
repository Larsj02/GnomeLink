//! Lets the bench addon and its program run against the fake game, so that the test in the real game does not fail on small things.
mod common;
#[path = "../examples/bench/run.rs"]
mod run;

use common::Wow;
use gnomelink::eye::{Eye, Game};
use gnomelink::ring::Ring;
use gnomelink::Config;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
struct Fake(Arc<Mutex<Wow>>);

impl Eye for Fake {
    fn games(&mut self) -> Vec<Game> {
        vec![Game { window: 1, minimized: false, width: 1920, program: None, start: None }]
    }
    fn grab(&mut self, _: &Game, x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
        Some(self.0.lock().unwrap().grab(x, y, w, h, Some((0, run::TOP))))
    }
}

#[test]
fn the_bench_works() {
    let home = tempfile::tempdir().unwrap();
    let addons = home.path().join("Interface").join("AddOns");
    let data = addons.join("GnomeLinkBench_Data");
    std::fs::create_dir_all(addons.join("GnomeLinkBench")).unwrap();
    common::fonts(&data);
    std::fs::write(data.join("d9207.ttf"), "").unwrap();
    Ring::setup(&data, run::WIDTH, run::HEIGHT).unwrap();
    let wow = Wow::new(&data);
    let ns = wow.addon("GnomeLinkBench");
    wow.lua.load(std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../bench/GnomeLinkBench/Bench.lua")).unwrap()).call::<()>(("GnomeLinkBench", ns)).unwrap();
    wow.lua.load("fire('ADDON_LOADED', 'GnomeLinkBench')").exec().unwrap();
    let (eye, stop) = (Fake(Arc::new(Mutex::new(wow))), Arc::new(AtomicBool::new(false)));
    let (own, end) = (eye.clone(), stop.clone());
    let game = std::thread::spawn(move || {
        let mut last = Instant::now();
        while !end.load(SeqCst) {
            own.0.lock().unwrap().step(last.elapsed().as_secs_f64());
            last = Instant::now();
            std::thread::sleep(Duration::from_millis(6));
        }
    });
    let job = |rate, still, whole| run::Job { secs: 2.5, rate, scale: 1, still, whole };
    let mut results = Vec::new();
    let config = Config::new("GLBE", "GnomeLinkBench", home.path()).picture(run::WIDTH, run::HEIGHT);
    run::run(config, eye.clone(), eye.clone(), &[job(0.0, false, false), job(60.0, false, false), job(60.0, true, false), job(60.0, false, true)], Duration::from_secs(10), |result| results.push(result)).unwrap();
    stop.store(true, SeqCst);
    game.join().unwrap();
    println!("{results:#?}");
    assert!(results[0]["game"]["fps"].as_f64().unwrap() > 50.0);
    let pictures = &results[1]["pictures"];
    assert!(pictures["new_per_s"].as_f64().unwrap() > 40.0 && pictures["backwards"] == 0 && pictures["damaged"] == 0);
    assert!(pictures["buttons"].as_i64().unwrap() >= 3);
    assert_eq!(results[2]["exact"], 1.0);
    assert!(results[3]["pictures"]["seen"].as_i64().unwrap() > 80 && results[3]["pictures"]["damaged"] == 0);
}
