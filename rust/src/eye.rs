//! Finds the window of the game and looks at the screen, like a screenshot. The process of the game is never opened.

use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::time::{Duration, SystemTime};
use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, UNICODE_STRING};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;
use windows_sys::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetClientRect, GetWindowThreadProcessId, IsIconic};

/// A window of the game
#[derive(Debug, Clone, PartialEq)]
pub struct Game {
    pub window: isize,
    pub minimized: bool,
    /// Pixels
    pub width: i32,
    pub program: Option<PathBuf>,
    pub start: Option<SystemTime>,
}

/// What the link needs to see. Tests bring their own.
pub trait Eye: Send {
    /// All windows of the game, the one in front first
    fn games(&mut self) -> Vec<Game>;
    /// A part of the picture of the game: B, G, R, X, top row first
    fn grab(&mut self, game: &Game, x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>>;
}

/// The real screen
#[derive(Default)]
pub struct Screen {
    known: HashMap<u32, (Option<PathBuf>, Option<SystemTime>)>,
}

/// Real pixels in this thread, whatever the rest of the program wants
fn real_pixels() {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

impl Eye for Screen {
    fn games(&mut self) -> Vec<Game> {
        real_pixels();
        let title: Vec<u16> = "World of Warcraft\0".encode_utf16().collect();
        let (mut found, mut window): (Vec<Game>, HWND) = (Vec::new(), null_mut());
        while found.len() < 20 {
            window = unsafe { FindWindowExW(null_mut(), window, null(), title.as_ptr()) };
            if window.is_null() {
                break;
            }
            let (mut process, mut rect): (u32, RECT) = (0, unsafe { std::mem::zeroed() });
            let minimized = unsafe {
                GetWindowThreadProcessId(window, &mut process);
                GetClientRect(window, &mut rect);
                IsIconic(window) != 0
            };
            let (program, start) = self.known.entry(process).or_insert_with(|| (program(process), start(process))).clone();
            found.push(Game { window: window as isize, minimized, width: rect.right, program, start });
        }
        if found.is_empty() {
            self.known.clear(); // Windows uses the numbers of processes again
        }
        found
    }

    fn grab(&mut self, game: &Game, x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
        real_pixels();
        let window = game.window as HWND;
        let mut point: POINT = unsafe { std::mem::zeroed() };
        if w <= 0 || h <= 0 || unsafe { IsIconic(window) != 0 || ClientToScreen(window, &mut point) == 0 } {
            return None;
        }
        unsafe {
            let screen = GetDC(null_mut());
            let memory = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(memory, bitmap);
            let mut data = vec![0u8; (w * h * 4) as usize];
            let copied = BitBlt(memory, 0, 0, w, h, screen, point.x + x, point.y + y, SRCCOPY) != 0;
            SelectObject(memory, old);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..std::mem::zeroed()
            };
            let good = copied && GetDIBits(memory, bitmap, 0, h as u32, data.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS) != 0;
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(null_mut(), screen);
            good.then_some(data)
        }
    }
}

/// Where the program of a process is. Only asks Windows.
fn program(process: u32) -> Option<PathBuf> {
    const PROCESS_ID_INFORMATION: i32 = 88;
    #[repr(C)]
    struct Question {
        process: usize,
        name: UNICODE_STRING,
    }
    let mut buffer = [0u16; 2048];
    let name = UNICODE_STRING { Length: 0, MaximumLength: 4096, Buffer: buffer.as_mut_ptr() };
    let mut question = Question { process: process as usize, name };
    let size = std::mem::size_of::<Question>() as u32;
    if unsafe { NtQuerySystemInformation(PROCESS_ID_INFORMATION, (&raw mut question).cast(), size, null_mut()) } < 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buffer[..question.name.Length as usize / 2]);
    // Windows calls the drive "\Device\HarddiskVolume3", we want its letter.
    ('A'..='Z').find_map(|letter| {
        let drive: Vec<u16> = format!("{letter}:\0").encode_utf16().collect();
        let mut device = [0u16; 512];
        let length = unsafe { QueryDosDeviceW(drive.as_ptr(), device.as_mut_ptr(), device.len() as u32) };
        let device = String::from_utf16_lossy(device.split(|c| *c == 0).next().filter(|d| length > 0 && !d.is_empty())?);
        let rest = path.strip_prefix(&device).filter(|rest| rest.starts_with('\\'))?;
        Some(PathBuf::from(format!("{letter}:{rest}")))
    })
}

/// When a process started, from the list of all processes
fn start(process: u32) -> Option<SystemTime> {
    const PROCESSES: i32 = 5;
    const START: usize = 32;
    const NUMBER: usize = 80; // places in SYSTEM_PROCESS_INFORMATION, 64 bit
    let mut buffer = vec![0u64; 1 << 17];
    let mut size = 0;
    while unsafe { NtQuerySystemInformation(PROCESSES, buffer.as_mut_ptr().cast(), buffer.len() as u32 * 8, &mut size) } < 0 {
        if buffer.len() > 1 << 22 {
            return None;
        }
        buffer.resize(buffer.len() * 2, 0);
    }
    let value = |at: usize| buffer.get(at / 8).copied();
    let mut at = 0;
    loop {
        if value(at + NUMBER)? == process as u64 {
            // Steps of 100 ns since 1601
            return Some(SystemTime::UNIX_EPOCH + Duration::from_nanos(value(at + START)?.checked_sub(116_444_736_000_000_000)? * 100));
        }
        match value(at)? as u32 as usize {
            0 => return None,
            next => at += next,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_knows_a_process() {
        let own = std::env::current_exe().unwrap();
        assert_eq!(crate::folder::key(&program(std::process::id()).unwrap()), crate::folder::key(&own));
        let age = start(std::process::id()).unwrap().elapsed().unwrap();
        assert!(age < Duration::from_secs(300), "{age:?}");
        assert_eq!((program(u32::MAX - 3), start(u32::MAX - 3)), (None, None));
    }
}
