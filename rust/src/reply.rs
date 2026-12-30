//! PC to game: answers in fonts. The other side is `Data.lua`.
//! WoW reads every file name only once per start, so a few files have very many names (hard links).

use crate::{checksum, font, lock};
use flate2::{write::ZlibEncoder, Compression};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const LINKS: usize = 1023; // names per file, the limit of NTFS
const HEADS: usize = 6; // files for the first part of an answer
const PARTS: usize = 4;
const FILES: usize = HEADS + PARTS - 1; // one each for part 2 to 4
const CHUNK: usize = 5500; // bytes per part
const VERSION: u8 = 1;

const PROGRESS: u8 = 0;
const DONE: u8 = 1;
const FAILED: u8 = 2;

fn name(folder: &Path, i: usize) -> PathBuf {
    folder.join(format!("d{i:04}.ttf"))
}

/// Writes in place, so that all names stay. Waits a moment if the game is reading the file.
fn overwrite(file: &Path, data: &[u8]) -> io::Result<()> {
    let mut tries = 0;
    loop {
        let result = OpenOptions::new().read(true).write(true).open(file).and_then(|mut file| {
            file.write_all(data)?;
            let _ = file.set_len(data.len() as u64); // more bytes at the end do no harm
            Ok(())
        });
        match result {
            Err(problem) if tries < 50 && problem.kind() != io::ErrorKind::NotFound => tries += 1,
            other => return other,
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Length (2), checksum (2), content. Filled up to a few sizes, so that short answers are ready soon.
fn encode(payload: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(CHUNK + 20);
    data.extend((payload.len() as u16).to_be_bytes());
    data.extend(checksum(payload).to_be_bytes());
    data.extend(payload);
    let size = [800, 1600, 3200, CHUNK + 20].into_iter().find(|n| *n >= data.len()).unwrap_or(data.len());
    data.resize(size, 0);
    data
}

fn pack(data: &Value) -> Vec<u8> {
    let mut packer = ZlibEncoder::new(Vec::new(), Compression::best());
    let _ = packer.write_all(data.to_string().as_bytes());
    packer.finish().unwrap_or_default()
}

#[derive(Default)]
struct Last {
    number: u32,
    turn: u8,
    expected: Option<u32>,
}

/// Writes the answers. A question can have several, the game always sees the latest.
pub struct Sender {
    folder: PathBuf,
    last: Mutex<Last>,
}

impl Sender {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Sender { folder: folder.into(), last: Mutex::default() }
    }

    /// The game waits for this answer now. Late answers to older questions are dropped.
    pub fn expect(&self, number: u32) {
        lock(&self.last).expected = Some(number);
    }

    /// `number` comes with the message, see [`crate::line::News`].
    pub fn send(&self, number: u32, data: &Value, done: bool) -> io::Result<()> {
        let payload = pack(data);
        if payload.len() > CHUNK * PARTS {
            return self.fail(number, "too_large");
        }
        self.write(number, &payload, if done { DONE } else { PROGRESS })
    }

    /// Ends the question without an answer.
    pub fn fail(&self, number: u32, reason: &str) -> io::Result<()> {
        let reason: String = reason.chars().take(1000).collect();
        self.write(number, &pack(&reason.into()), FAILED)
    }

    fn write(&self, number: u32, payload: &[u8], kind: u8) -> io::Result<()> {
        let mut last = lock(&self.last);
        if last.expected.is_some_and(|expected| expected != number) {
            return Ok(());
        }
        let turn = if last.number == number { last.turn % 255 + 1 } else { 1 };
        (last.number, last.turn) = (number, turn);
        let chunks: Vec<&[u8]> = payload.chunks(CHUNK).collect();
        for part in (1..=chunks.len()).rev() {
            // part 1 last: who sees it finds the others too
            let mut content = vec![VERSION, kind];
            content.extend(number.to_be_bytes());
            content.extend([turn, part as u8, chunks.len() as u8]);
            content.extend(chunks[part - 1]);
            let file = font::build(&encode(&content));
            for base in if part == 1 { 0..HEADS } else { HEADS + part - 2..HEADS + part - 1 } {
                overwrite(&name(&self.folder, base * LINKS + 1), &file)?;
            }
        }
        Ok(())
    }
}

/// Is everything there that [`setup`] makes?
pub fn ready(folder: &Path) -> bool {
    name(folder, FILES * LINKS).exists()
}

/// Makes the files for the game. WoW only knows them after a restart.
pub fn setup(folder: &Path, interface: u32) -> io::Result<()> {
    if fs::symlink_metadata(folder).is_ok_and(|found| found.file_type().is_symlink()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "The data folder is a link. WoW needs a real folder there."));
    }
    fs::create_dir_all(folder)?;
    let title = folder.file_name().unwrap_or_default().to_string_lossy();
    fs::write(folder.join(format!("{title}.toc")), format!("## Interface: {interface}\n## Title: {title}\n## Notes: Files that an app exchanges with its addon. Do not delete.\n"))?;
    let blank = font::build(&encode(&[VERSION, 0, 0, 0, 0, 0, 0, 1, 1]));
    for i in 1..=FILES * LINKS {
        let (file, base) = (name(folder, i), name(folder, (i - 1) / LINKS * LINKS + 1));
        if file.exists() {
            continue;
        } else if file == base {
            fs::write(file, &blank)?;
        } else {
            fs::hard_link(base, file)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encode_fills_up_to_steps() {
        assert_eq!(encode(&[1, 2]).len(), 800);
        assert_eq!(encode(&vec![1; 797]).len(), 1600);
        assert_eq!(encode(&vec![1; CHUNK + 9]).len(), CHUNK + 20);
        assert_eq!(encode(&[1, 2])[..6], [0, 2, 4, 100, 1, 2]); // (33 + 1) * 33 + 2 = 1124 = 4 * 256 + 100
    }

    #[test]
    fn answers_keep_all_names() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("Test_Data");
        assert!(!ready(&folder));
        setup(&folder, 16001).unwrap();
        assert!(ready(&folder));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), FILES * LINKS + 1);
        Sender::new(&folder).send(9, &json!({"text": "ä"}), true).unwrap();
        let (first, other) = (fs::read(name(&folder, 1)).unwrap(), fs::read(name(&folder, 700)).unwrap());
        assert!(first == other && first != font::build(&encode(&[VERSION, 0, 0, 0, 0, 0, 0, 1, 1])));
        setup(&folder, 16001).unwrap(); // must not reset anything
        assert!(first == fs::read(name(&folder, 1)).unwrap());
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        assert!(Sender::new(home.path()).send(1, &json!({}), true).is_err());
    }
}
