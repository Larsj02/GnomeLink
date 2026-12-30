//! Measures GnomeLink in the real game, in less than two minutes.
//!   cargo run --release --example bench -- install        copies the addon and makes its files; restart WoW afterwards
//!   cargo run --release --example bench                   the whole plan
//!   cargo run --release --example bench -- 10:72:2        only this: 10 seconds, 72 pictures per second, double size; :1 behind it checks whole pictures
//! Do not use the PC meanwhile. The picture appears in the top left corner of the game.

#[path = "../install.rs"]
mod install;
mod run;

use gnomelink::{eye, folder, Config, Link};
use run::Job;
use std::time::Duration;

fn main() {
    let game = install::game();
    let config = Config::new("GLBE", "GnomeLinkBench", &game).picture(run::WIDTH, run::HEIGHT);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.iter().any(|text| text == "install") {
        install::install(&game, "bench", "GnomeLinkBench");
        drop(Link::open(config, |_| {}).unwrap());
        println!("Ready in {}. Now restart WoW.", folder::addons(&game).display());
        return;
    }
    let mut jobs: Vec<Job> = arguments.iter().filter_map(|text| {
        let numbers: Vec<f32> = text.split(':').map(|part| part.parse().ok()).collect::<Option<_>>()?;
        Some(Job { secs: numbers[0], rate: *numbers.get(1)?, scale: *numbers.get(2)? as i32, still: false, whole: numbers.len() > 3 })
    }).collect();
    if jobs.is_empty() {
        let job = |secs, rate| Job { secs, rate, scale: 2, still: false, whole: false };
        jobs = vec![job(8.0, 0.0), job(42.0, 72.0), job(8.0, 0.0), Job { whole: true, ..job(10.0, 72.0) }, Job { still: true, ..job(4.0, 72.0) }];
    }
    let result = run::run(config, eye::Screen::default(), eye::Screen::default(), &jobs, Duration::from_secs(3600), |result| {
        println!("{}", serde_json::to_string_pretty(&result).unwrap());
    });
    if let Err(problem) = result {
        eprintln!("{problem}");
        std::process::exit(1);
    }
}
