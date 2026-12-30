//! Copies an addon of this repository into the game. A real app brings its addon as an archive, see `update::install_addon`.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

/// The folder of the game: the first argument that is one, or the installed Forever
pub fn game() -> PathBuf {
    let chosen = std::env::args().skip(1).find_map(|text| gnomelink::folder::game(Path::new(&text), "_forever_"));
    chosen.or_else(|| gnomelink::folder::find().into_iter().find(|game| game.ends_with("_forever_"))).expect("Where is WoW? Give me its folder.")
}

pub fn install(game: &Path, from: &str, addon: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let target = gnomelink::folder::addons(game).join(addon);
    copy(&root.join(from).join(addon), &target);
    copy(&root.join("lua/GnomeLink"), &target.join("GnomeLink"));
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for file in fs::read_dir(from).unwrap().flatten().filter(|file| file.path().is_file()) {
        fs::copy(file.path(), to.join(file.file_name())).unwrap();
    }
}

fn main() {
    let game = game();
    install(&game, "example", "GnomeLinkExample");
    println!("GnomeLinkExample is in {}", game.display());
}
