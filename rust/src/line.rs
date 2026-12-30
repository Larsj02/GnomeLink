//! Game to PC: a line of colored squares. The other side is `Line.lua`.

use crate::checksum;

/// The first row of the first line, and the distance between two lines, in pixels
pub const FIRST_ROW: i32 = 20;
pub const ROW: i32 = 2;
/// So many addons can show a line at the same time.
pub const PLACES: i32 = 16;
/// A line is at most this wide, in pixels.
pub const WIDTH: i32 = 1280;

const MAGIC: [u8; 2] = [0xC9, 0x4B];
pub const VERSION: u8 = 1;
const HEAD: usize = 19;

/// What one line says
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub session: u16,
    /// The protocol number of the addon
    pub addon: u8,
    pub state: Vec<u16>,
    /// Number of the last one in `events`
    pub last_event: u16,
    pub events: Vec<Vec<u16>>,
    /// Number of the picture the game asked for last
    pub picture: u16,
    pub part: Option<Part>,
}

/// One page of a message
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub number: u16,
    pub page: u8,
    pub pages: u8,
    pub content: Vec<u8>,
}

/// One row of pixels (B, G, R, X) becomes bytes: three bits per square, red first.
fn bytes(row: &[u8]) -> impl Iterator<Item = u8> + '_ {
    let mut bits = row.chunks_exact(8).flat_map(|two| [two[6], two[5], two[4]]).map(|color| (color > 32) as u8);
    std::iter::from_fn(move || (0..8).try_fold(0, |byte, _| Some(byte << 1 | bits.next()?)))
}

/// Which version of the line does the addon with this id show? Works for later versions too, because these eight bytes
/// never change: C9 4B, the version, the version with all bits turned over, the id.
pub fn version(row: &[u8], id: &[u8; 4]) -> Option<u8> {
    let head: Vec<u8> = bytes(row).take(8).collect();
    (head.len() == 8 && head[..2] == MAGIC && head[3] == !head[2] && head[4..] == *id).then(|| head[2])
}

/// Reads the line of the addon with this id. Nothing if it is another one, covered or damaged.
pub fn decode(row: &[u8], id: &[u8; 4]) -> Option<Line> {
    if version(row, id)? != VERSION {
        return None;
    }
    let all: Vec<u8> = bytes(row).collect();
    let two = |at: usize| Some(u16::from_be_bytes([*all.get(at)?, *all.get(at + 1)?]));
    let (states, events, length) = (*all.get(11)? as usize, *all.get(12)?, two(17)? as usize);
    let mut at = HEAD;
    let mut take = |n: usize| {
        let values = (0..n).map(|i| two(at + i * 2)).collect::<Option<Vec<u16>>>();
        at += n * 2;
        values
    };
    let state = take(states)?;
    let mut found = Vec::new();
    for _ in 0..events {
        let n = *all.get(at)? as usize;
        at += 1;
        found.push((0..n).map(|i| two(at + i * 2)).collect::<Option<Vec<u16>>>()?);
        at += n * 2;
    }
    let content = all.get(at..at + length)?;
    at += length;
    if two(at)? != checksum(&all[2..at]) {
        return None;
    }
    let part = match content {
        [] => None,
        [a, b, page, pages, rest @ ..] => Some(Part { number: u16::from_be_bytes([*a, *b]), page: *page, pages: *pages, content: rest.into() }),
        _ => return None,
    };
    Some(Line { session: two(8)?, addon: all[10], state, last_event: two(13)?, events: found, picture: two(15)?, part })
}

/// What is new in a line
#[derive(Debug, Default, PartialEq)]
pub struct News {
    /// The first line at all, or the first after the game loaded its interface again
    pub restarted: bool,
    pub events: Vec<Vec<u16>>,
    /// A complete message: its number (session and number) and its packed content
    pub message: Option<(u32, Vec<u8>)>,
}

/// Turns many looks at the same line into events and messages that arrive exactly once.
#[derive(Default)]
pub struct Reader {
    session: Option<u16>,
    last_event: u16,
    open: Option<(u16, Vec<Option<Vec<u8>>>)>,
    done: Option<u16>,
}

impl Reader {
    pub fn add(&mut self, line: &Line) -> News {
        let mut news = News::default();
        if self.session != Some(line.session) {
            *self = Reader { session: Some(line.session), last_event: line.last_event, ..Reader::default() };
            news.restarted = true;
        }
        let new = (line.last_event.wrapping_sub(self.last_event) as i16).max(0) as usize;
        if new > 0 {
            news.events = line.events[line.events.len().saturating_sub(new)..].to_vec();
            self.last_event = line.last_event;
        }
        if let Some(part) = &line.part {
            news.message = self.page(part).map(|content| ((line.session as u32) << 16 | part.number as u32, content));
        }
        news
    }

    fn page(&mut self, part: &Part) -> Option<Vec<u8>> {
        if self.done == Some(part.number) || part.page == 0 || part.page > part.pages {
            return None;
        }
        if !self.open.as_ref().is_some_and(|(number, pages)| *number == part.number && pages.len() == part.pages as usize) {
            self.open = Some((part.number, vec![None; part.pages as usize]));
        }
        let (_, pages) = self.open.as_mut()?;
        pages[part.page as usize - 1] = Some(part.content.clone());
        if pages.iter().any(Option::is_none) {
            return None;
        }
        self.done = Some(part.number);
        self.open.take().map(|(_, pages)| pages.into_iter().flatten().flatten().collect())
    }
}
