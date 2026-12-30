//! GnomeLink: a World of Warcraft addon and a program on the same PC talk to each other.
//! The Lua side is in `lua/GnomeLink`.

pub mod eye;
pub mod folder;
pub mod font;
pub mod line;
mod link;
pub mod reply;
pub mod ring;
pub mod update;

pub use link::{Ask, Config, Link, Status};

/// The checksum of everything that crosses the border, in both directions
pub fn checksum(data: &[u8]) -> u16 {
    data.iter().fold(1u32, |check, b| (check * 33 + *b as u32) % 65521) as u16
}

/// A panic in one thread must not take the others down.
pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}
