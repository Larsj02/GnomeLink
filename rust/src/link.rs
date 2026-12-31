//! The connection to one addon

use crate::eye::{Eye, Game, Screen};
use crate::line::{self, Line, Reader};
use crate::reply::{self, Sender};
use crate::ring::{Ring, RingStats};
use crate::{folder, lock};
use serde_json::Value;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SILENCE: Duration = Duration::from_secs(1); // without a line for so long, nothing counts any more
// Every look costs one refresh of the monitor, and all programs that look wait in the same line.
// So only those that show pictures look as often as they can.
const FAST: Duration = Duration::from_millis(1);
const CALM: Duration = Duration::from_millis(25);
const SEARCH: Duration = Duration::from_millis(50); // between looks while there is no line
const WINDOWS: Duration = Duration::from_millis(500); // between looks for the game and its folder
const MOST_EVENTS: usize = 1000;
const MOST_MESSAGE: u64 = 8 << 20;
const NOTE: &str = "GnomeLink.txt";

/// Which addon, and where
#[derive(Debug, Clone)]
pub struct Config {
    /// The same four letters as in the addon
    pub id: [u8; 4],
    /// Name of the addon folder
    pub addon: String,
    /// Name of the folder for the data, next to the addon
    pub data: String,
    /// The same number as in the addon
    pub protocol: u8,
    /// Folder of the game, see [`folder::find`]
    pub game: PathBuf,
    /// Width and height, if the program shows pictures
    pub picture: Option<(usize, usize)>,
}

impl Config {
    /// The data folder is `<addon>_Data`.
    pub fn new(id: &str, addon: &str, game: impl Into<PathBuf>) -> Config {
        let id = id.as_bytes().try_into().expect("the id needs four letters");
        Config { id, addon: addon.into(), data: format!("{addon}_Data"), protocol: 1, game: game.into(), picture: None }
    }

    pub fn protocol(mut self, protocol: u8) -> Config {
        self.protocol = protocol;
        self
    }

    pub fn picture(mut self, width: usize, height: usize) -> Config {
        self.picture = Some((width, height));
        self
    }
}

/// How the connection is right now
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    AddonMissing,
    NoGame,
    Minimized,
    /// The game does not know the new files yet.
    RestartNeeded,
    /// No line on the screen: loading screen, addon turned off, covered, HDR or a color filter
    NotVisible,
    AddonOld,
    AppOld,
    Connected,
}

/// A question from the game. Without an answer it fails there.
pub struct Ask {
    pub name: String,
    pub data: Value,
    number: u32,
    sender: Arc<Sender>,
    open: bool,
}

impl Ask {
    /// News before the answer
    pub fn progress(&self, data: &Value) {
        let _ = self.sender.send(self.number, data, false);
    }

    pub fn done(mut self, data: &Value) {
        self.open = false;
        let _ = self.sender.send(self.number, data, true);
    }

    pub fn fail(mut self, reason: &str) {
        self.open = false;
        let _ = self.sender.fail(self.number, reason);
    }
}

impl Drop for Ask {
    fn drop(&mut self) {
        if self.open {
            let _ = self.sender.fail(self.number, "failed");
        }
    }
}

struct Now {
    status: Status,
    state: Vec<u16>,
    events: Vec<Vec<u16>>,
}

/// The connection. Drop it to end it.
pub struct Link {
    now: Arc<Mutex<Now>>,
    ring: Option<Arc<Ring>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Makes the files that the game needs. True if there was something to do.
fn setup(config: &Config) -> io::Result<bool> {
    let folder = folder::addons(&config.game).join(&config.data);
    let ready = reply::ready(&folder) && config.picture.is_none_or(|(w, h)| Ring::ready(&folder, w, h));
    if !ready {
        reply::setup(&folder, folder::interface(&config.game).unwrap_or(16001))?;
        if let Some((width, height)) = config.picture {
            Ring::setup(&folder, width, height)?;
        }
        // Its date says since when the game can know the files.
        std::fs::write(folder.join(NOTE), "These files belong to an app and its addon, which talk to each other with GnomeLink.\n")?;
    }
    Ok(!ready)
}

impl Link {
    /// Opens the connection. The first time it makes the data files, which takes some seconds.
    /// Every question gets its own thread.
    pub fn open(config: Config, handler: impl Fn(Ask) + Send + Sync + 'static) -> io::Result<Link> {
        Self::with_eye(config, Screen::default(), handler)
    }

    pub fn with_eye(config: Config, eye: impl Eye + 'static, handler: impl Fn(Ask) + Send + Sync + 'static) -> io::Result<Link> {
        setup(&config)?;
        let data = folder::addons(&config.game).join(&config.data);
        let ring = match config.picture {
            Some((width, height)) => Some(Arc::new(Ring::open(&data, width, height)?)),
            None => None,
        };
        let now = Arc::new(Mutex::new(Now { status: Status::NotVisible, state: Vec::new(), events: Vec::new() }));
        let stop = Arc::new(AtomicBool::new(false));
        let mut watch = Watch {
            key: folder::key(&config.game), made: std::fs::metadata(data.join(NOTE)).and_then(|note| note.modified()).ok(),
            sender: Arc::new(Sender::new(data)), config, eye, handler: Arc::new(handler), now: now.clone(), ring: ring.clone(),
            reader: Reader::default(), place: None, seen: None, moved: None, picture: None,
        };
        watch.look_for_games();
        let end = stop.clone();
        let thread = std::thread::Builder::new().name("gnomelink".into()).spawn(move || {
            let mut windows = Instant::now();
            while !end.load(SeqCst) {
                if windows.elapsed() > WINDOWS {
                    windows = Instant::now();
                    watch.look_for_games();
                }
                std::thread::sleep(watch.look());
            }
        })?;
        Ok(Link { now, ring, stop, thread: Some(thread) })
    }

    pub fn status(&self) -> Status {
        lock(&self.now).status
    }

    /// The numbers of `link:SetState`. Empty when the connection is gone, so that no key stays pressed.
    pub fn state(&self) -> Vec<u16> {
        lock(&self.now).state.clone()
    }

    /// The events since the last call
    pub fn events(&self) -> Vec<Vec<u16>> {
        std::mem::take(&mut lock(&self.now).events)
    }

    /// The newest picture: B, G, R and one unused byte per pixel, top row first. Call it as often as you like.
    pub fn picture(&self, pixels: &[u8]) {
        self.ring.as_ref().expect("Config::picture is missing").put(pixels);
    }

    /// The next picture shows something else, maybe in another size: call it together with `SetPart` in the addon.
    pub fn renew_picture(&self) {
        self.ring.as_ref().expect("Config::picture is missing").renew();
    }

    pub fn picture_stats(&self) -> RingStats {
        self.ring.as_ref().map(|ring| ring.stats()).unwrap_or_default()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Watch<E, H> {
    config: Config,
    key: String,
    made: Option<std::time::SystemTime>,
    eye: E,
    handler: Arc<H>,
    sender: Arc<Sender>,
    now: Arc<Mutex<Now>>,
    ring: Option<Arc<Ring>>,
    reader: Reader,
    place: Option<(Game, i32)>, // where the line was last
    seen: Option<Instant>, // and when
    moved: Option<Instant>, // when the game asked for a picture
    picture: Option<u16>,
}

enum Found {
    Line(Line),
    Later, // a version of the line that we do not know
}

impl<E: Eye, H: Fn(Ask) + Send + Sync + 'static> Watch<E, H> {
    /// What keeps us from looking for a line at all?
    fn obstacle(&self, games: &[Game]) -> Option<Status> {
        if !folder::addons(&self.config.game).join(&self.config.addon).is_dir() {
            Some(Status::AddonMissing)
        } else if games.is_empty() {
            Some(Status::NoGame)
        } else if games.iter().all(|game| game.minimized) {
            Some(Status::Minimized)
        } else if games.iter().all(|game| matches!((game.start, self.made), (Some(start), Some(made)) if start < made)) {
            Some(Status::RestartNeeded)
        } else {
            None
        }
    }

    fn games(&mut self) -> Vec<Game> {
        let own = |program: &Path| program.parent().is_some_and(|folder| folder::key(folder) == self.key);
        let games = self.eye.games();
        games.into_iter().filter(|game| game.program.as_deref().is_none_or(own)).collect()
    }

    /// The slow part: which games run, and is everything installed?
    fn look_for_games(&mut self) {
        let games = self.games();
        if let Some(status) = self.obstacle(&games) {
            self.lose(status);
            self.place = None;
            return;
        }
        // The window may have a new size.
        if let Some((game, _)) = &mut self.place {
            match games.iter().find(|new| new.window == game.window && !new.minimized) {
                Some(new) => *game = new.clone(),
                None => self.place = None,
            }
        }
        if self.place.is_none() {
            self.place = games.iter().filter(|game| !game.minimized).find_map(|game| self.search(game).map(|place| (game.clone(), place)));
        }
        if self.place.is_none() {
            self.silence();
        }
    }

    /// Looks at all places where a line can be.
    fn search(&mut self, game: &Game) -> Option<i32> {
        let width = game.width.min(line::WIDTH);
        let area = self.eye.grab(game, 0, line::FIRST_ROW, width, line::PLACES * line::ROW)?;
        let row = width as usize * 4;
        (0..line::PLACES).find(|place| line::version(&area[(place * line::ROW + 1) as usize * row..][..row], &self.config.id).is_some())
    }

    fn read(&mut self) -> Option<Found> {
        let (game, place) = self.place.as_ref()?;
        let row = self.eye.grab(game, 0, line::FIRST_ROW + place * line::ROW + 1, game.width.min(line::WIDTH), 1)?;
        match line::decode(&row, &self.config.id) {
            Some(line) => Some(Found::Line(line)),
            None => line::version(&row, &self.config.id).filter(|version| *version > line::VERSION).map(|_| Found::Later),
        }
    }

    /// One look at the line. Returns how long to wait for the next one.
    fn look(&mut self) -> Duration {
        let line = match self.read() {
            Some(Found::Line(line)) if line.addon == self.config.protocol => line,
            other => {
                match other {
                    Some(Found::Line(line)) if line.addon < self.config.protocol => self.lose(Status::AddonOld),
                    Some(_) => self.lose(Status::AppOld),
                    None if self.place.is_some() => self.silence(),
                    None => {}
                }
                return if self.place.is_some() { CALM } else { SEARCH };
            }
        };
        self.seen = Some(Instant::now());
        if self.picture.replace(line.picture) != Some(line.picture) {
            self.moved = self.seen;
        }
        if let Some(ring) = &self.ring {
            ring.heard(line.picture);
        }
        let news = self.reader.add(&line);
        {
            let mut now = lock(&self.now);
            (now.status, now.state) = (Status::Connected, line.state);
            now.events.extend(news.events);
            let extra = now.events.len().saturating_sub(MOST_EVENTS);
            now.events.drain(..extra);
        }
        if let Some((number, packed)) = news.message {
            self.answer(number, &packed);
        }
        if self.ring.is_some() && self.moved.is_some_and(|at| at.elapsed() < SILENCE) { FAST } else { CALM }
    }

    fn answer(&self, number: u32, packed: &[u8]) {
        self.sender.expect(number);
        let mut text = Vec::new();
        let _ = flate2::read::ZlibDecoder::new(packed).take(MOST_MESSAGE).read_to_end(&mut text);
        let (sender, handler) = (self.sender.clone(), self.handler.clone());
        let message = serde_json::from_slice::<Value>(&text).ok();
        std::thread::spawn(move || {
            let Some(mut message) = message else {
                let _ = sender.fail(number, "damaged");
                return;
            };
            let name = message["name"].as_str().unwrap_or_default().into();
            handler(Ask { name, data: message["data"].take(), number, sender, open: true })
        });
    }

    fn lose(&mut self, status: Status) {
        self.seen = None;
        let mut now = lock(&self.now);
        now.status = status;
        now.state.clear();
    }

    /// No line. After a moment that means that the connection is gone.
    fn silence(&mut self) {
        if self.seen.is_none_or(|seen| seen.elapsed() > SILENCE) {
            self.lose(Status::NotVisible);
            self.place = None; // search all places
        }
    }
}
