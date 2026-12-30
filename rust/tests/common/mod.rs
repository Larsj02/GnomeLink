//! A fake WoW that runs the real Lua files.
#![allow(dead_code)]

use mlua::{Function, Lua, LuaSerdeExt as _, Table, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FILES: [&str; 4] = ["Core.lua", "Line.lua", "Data.lua", "Screen.lua"];
/// Other projects use this fake game too, from their own folder.
const LUA: &str = match option_env!("GNOMELINK_LUA") {
    Some(folder) => folder,
    None => "../lua/GnomeLink",
};
const MEMORY: usize = 64 << 20; // unused pictures the game keeps

type Pixels = Arc<Vec<u8>>;

struct Picture {
    name: String,
    start: Instant,
    old: bool,
    pixels: Arc<Mutex<Option<Pixels>>>,
}

#[derive(Default)]
struct Pictures {
    asked: Vec<Picture>,
    kept: Vec<(String, Pixels)>, // oldest first
}

pub struct Wow {
    pub lua: Lua,
    pub folder: PathBuf,
    pictures: Arc<Mutex<Pictures>>,
}

fn file_name(path: &str) -> String {
    path.rsplit('\\').next().unwrap().into()
}

/// Reads like the game: nobody may write or replace the file meanwhile.
fn read_like_the_game(path: &Path) -> Option<Vec<u8>> {
    use std::os::windows::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new().read(true).share_mode(1).open(path).ok()?;
    let mut data = Vec::new();
    file.read_to_end(&mut data).ok()?;
    Some(data)
}

/// 1023 names belong to one font file. Making them all takes seconds, so tests only have the first ones.
fn font_file(folder: &Path, name: &str) -> PathBuf {
    let i: usize = name[1..5].parse().unwrap();
    folder.join(if i <= 9 * 1023 { format!("d{:04}.ttf", (i - 1) / 1023 * 1023 + 1) } else { name.into() })
}

/// The part of `reply::setup` that a test needs
pub fn fonts(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    for i in 0..9 {
        std::fs::write(folder.join(format!("d{:04}.ttf", i * 1023 + 1)), gnomelink::font::build(&[0; 800])).unwrap();
    }
}

/// Widths of the letters from U+E000 on
fn letters(font: &[u8]) -> Vec<u16> {
    let word = |at: usize| u16::from_be_bytes([font[at], font[at + 1]]);
    let table = |name: &[u8]| {
        let entry = (0..word(4) as usize).map(|i| 12 + i * 16).find(|at| &font[*at..at + 4] == name).unwrap();
        u32::from_be_bytes(font[entry + 8..entry + 12].try_into().unwrap()) as usize
    };
    let (metrics, count, hmtx) = (word(table(b"hhea") + 34) as usize, word(table(b"maxp") + 4) as usize, table(b"hmtx"));
    (3..count).map(|i| word(hmtx + i.min(metrics - 1) * 4)).collect()
}

impl Wow {
    /// `folder` is the data folder of the addon.
    pub fn new(folder: &Path) -> Wow {
        let (lua, pictures) = (Lua::new(), Arc::new(Mutex::new(Pictures::default())));
        let g = lua.globals();
        let fonts: Arc<Mutex<HashMap<String, Vec<u16>>>> = Arc::default(); // read once per start of the game
        let (known, place) = (fonts.clone(), folder.to_path_buf());
        g.set("font_load", lua.create_function(move |_, file: String| {
            let mut known = known.lock().unwrap();
            let name = file_name(&file);
            if !known.contains_key(&name) {
                let Some(data) = read_like_the_game(&font_file(&place, &name)) else { return Ok(false) };
                known.insert(name, letters(&data));
            }
            Ok(true)
        }).unwrap()).unwrap();
        g.set("font_width", lua.create_function(move |_, (file, text): (String, mlua::String)| {
            let first = String::from_utf8_lossy(&text.as_bytes()).chars().next().unwrap() as usize - 0xE000;
            let width = fonts.lock().unwrap().get(&file_name(&file)).map_or(500, |all| all.get(first).copied().unwrap_or(500));
            Ok((width as f64 * 64.0 / 1000.0).floor() + 1.0 + 16.0) // whole pixels, and the T behind it
        }).unwrap()).unwrap();
        g.set("zip", lua.create_function(|lua, (text, _): (mlua::String, Value)| {
            let mut out = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
            out.write_all(&text.as_bytes()).unwrap();
            lua.create_string(out.finish().unwrap())
        }).unwrap()).unwrap();
        g.set("unzip", lua.create_function(|lua, (data, _): (mlua::String, Value)| {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(&data.as_bytes()[..]).read_to_end(&mut out)?;
            lua.create_string(out)
        }).unwrap()).unwrap();
        g.set("to_json", lua.create_function(|lua, value: Value| {
            let value: serde_json::Value = lua.from_value(value)?;
            Ok(value.to_string())
        }).unwrap()).unwrap();
        g.set("from_json", lua.create_function(|lua, text: String| {
            let value: serde_json::Value = serde_json::from_str(&text).map_err(mlua::Error::external)?;
            lua.to_value(&value)
        }).unwrap()).unwrap();
        let (all, place) = (pictures.clone(), folder.to_path_buf());
        g.set("picture_load", lua.create_function(move |_, file: String| {
            let mut all = all.lock().unwrap();
            let name = file_name(&file);
            let kept = all.kept.iter().position(|(known, _)| *known == name).map(|i| all.kept.remove(i));
            let pixels = Arc::new(Mutex::new(kept.as_ref().map(|(_, pixels)| pixels.clone())));
            if let Some(kept) = &kept {
                all.kept.push(kept.clone());
            } else {
                let (path, target) = (place.join(&name), pixels.clone());
                std::thread::spawn(move || {
                    if let Some(data) = read_like_the_game(&path) {
                        *target.lock().unwrap() = Some(Arc::new(data));
                    }
                });
            }
            all.asked.push(Picture { name, start: Instant::now(), old: kept.is_some(), pixels });
            Ok(all.asked.len())
        }).unwrap()).unwrap();
        let all = pictures.clone();
        g.set("picture_ready", lua.create_function(move |_, i: usize| {
            let mut all = all.lock().unwrap();
            let picture = &all.asked[i - 1];
            if picture.old {
                return Ok(true);
            }
            let Some(pixels) = picture.pixels.lock().unwrap().clone() else { return Ok(false) };
            if picture.start.elapsed() < Duration::from_millis(12) {
                return Ok(false);
            }
            let name = picture.name.clone();
            if !all.kept.iter().any(|(known, _)| *known == name) {
                all.kept.push((name, pixels));
                while all.kept.iter().map(|(_, pixels)| pixels.len()).sum::<usize>() > MEMORY {
                    all.kept.remove(0);
                }
            }
            Ok(true)
        }).unwrap()).unwrap();
        lua.load(include_str!("wow.lua")).set_name("wow.lua").exec().unwrap();
        Wow { lua, folder: folder.into(), pictures }
    }

    /// Loads GnomeLink as part of an addon and returns the private table of the addon.
    pub fn addon(&self, name: &str) -> Table {
        let ns = self.lua.create_table().unwrap();
        for file in FILES {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(LUA).join(file);
            if let Ok(code) = std::fs::read(&path) {
                self.lua.load(code).set_name(format!("@{file}")).call::<()>((name, &ns)).unwrap();
            }
        }
        ns
    }

    /// Runs Lua with `ns` as the private table of the addon.
    pub fn run(&self, ns: &Table, code: &str) {
        self.lua.load(format!("local ns = ... {code}")).call::<()>(ns).unwrap();
    }

    pub fn get<T: mlua::FromLua>(&self, code: &str) -> T {
        self.lua.load(code).eval().unwrap()
    }

    pub fn step(&self, seconds: f64) {
        self.lua.globals().get::<Function>("step").unwrap().call::<()>(seconds).unwrap();
    }

    /// A part of the screen: B, G, R, X. The picture of `Screen` stands at `picture`, scaled 1 to 1.
    pub fn grab(&self, x: i32, y: i32, w: i32, h: i32, picture: Option<(i32, i32)>) -> Vec<u8> {
        let mut out = vec![0u8; (w * h * 4) as usize];
        let mut dot = |px: i32, py: i32, color: [u8; 3]| {
            if px >= x && py >= y && px < x + w && py < y + h {
                let at = (((py - y) * w + px - x) * 4) as usize;
                out[at..at + 3].copy_from_slice(&color);
            }
        };
        if let (Some((left, top)), Some(i)) = (picture, self.get::<Option<usize>>("front()")) {
            let data = self.pictures.lock().unwrap().asked[i - 1].pixels.lock().unwrap().clone().unwrap();
            let size = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]) as i32;
            let (pw, ph) = (size(12), size(14));
            for py in y.max(top)..(y + h).min(top + ph) {
                for px in x.max(left)..(x + w).min(left + pw) {
                    let at = 18 + (((ph - 1 - (py - top)) * pw + px - left) * 4) as usize;
                    dot(px, py, [data[at], data[at + 1], data[at + 2]]);
                }
            }
        }
        let squares: Vec<i64> = self.get("squares()");
        for s in squares.chunks(3) {
            let color = [s[2] as u8, (s[2] >> 8) as u8, (s[2] >> 16) as u8];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                dot(s[0] as i32 + dx, s[1] as i32 + dy, color);
            }
        }
        out
    }

    /// One row of pixels as the line decoder wants it
    pub fn row(&self, place: i32, width: i32) -> Vec<u8> {
        self.grab(0, 20 + place * 2 + 1, width, 1, None)
    }
}
