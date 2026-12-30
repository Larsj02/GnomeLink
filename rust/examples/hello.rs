//! The other side of `example/GnomeLinkExample`: gets the mouse position and draws a dot there.
//! After the first start, restart WoW and type `/gnomelink` in the game.

#[path = "install.rs"]
mod install;

use gnomelink::{Config, Link};
use serde_json::json;
use std::time::Duration;

const SIZE: usize = 256;

fn main() -> std::io::Result<()> {
    let game = install::game();
    install::install(&game, "example", "GnomeLinkExample");
    println!("Making the files, this takes a moment the first time ...");
    let link = Link::open(Config::new("GLEX", "GnomeLinkExample", game).picture(SIZE, SIZE), |ask| match ask.name.as_str() {
        "hello" => {
            let text = format!("Hello {}!", ask.data["name"].as_str().unwrap_or("you"));
            ask.done(&json!(text))
        }
        _ => ask.fail("unknown"),
    })?;
    let (mut status, mut time) = (None, 0u32);
    loop {
        if status != Some(link.status()) {
            status = Some(link.status());
            println!("{:?}", link.status());
        }
        if let [x, y] = link.state()[..] {
            link.picture(&draw(x as i32, y as i32, time));
        }
        time += 1;
        std::thread::sleep(Duration::from_millis(16));
    }
}

/// A dot on a background that slowly changes. B, G, R and one unused byte per pixel.
fn draw(x: i32, y: i32, time: u32) -> Vec<u8> {
    let mut picture = Vec::with_capacity(SIZE * SIZE * 4);
    for row in 0..SIZE as i32 {
        for column in 0..SIZE as i32 {
            let near = (row - y).pow(2) + (column - x).pow(2) < 100;
            picture.extend(if near { [255; 4] } else { [(time / 4 % 128) as u8, (row / 2) as u8, (column / 2) as u8, 0] });
        }
    }
    picture
}
