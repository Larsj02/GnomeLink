mod common;
use common::Wow;
use gnomelink::eye::{Eye, Game};
use gnomelink::{Ask, Config, Link, Status};
use serde_json::json;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Looks at the fake game instead of the screen.
#[derive(Clone)]
struct Fake {
    wow: Arc<Mutex<Wow>>,
    games: Arc<Mutex<Vec<Game>>>,
    covered: Arc<Mutex<bool>>,
}

impl Eye for Fake {
    fn games(&mut self) -> Vec<Game> {
        self.games.lock().unwrap().clone()
    }
    fn grab(&mut self, _: &Game, x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
        if *self.covered.lock().unwrap() {
            return Some(vec![0; (w * h * 4) as usize]);
        }
        Some(self.wow.lock().unwrap().grab(x, y, w, h, None))
    }
}

struct World {
    eye: Fake,
    ns: mlua::Table,
    game: PathBuf,
    _home: tempfile::TempDir,
}

fn world(protocol: u8) -> World {
    let home = tempfile::tempdir().unwrap();
    let game = home.path().join("_forever_");
    let addons = game.join("Interface").join("AddOns");
    std::fs::create_dir_all(addons.join("Test")).unwrap();
    // Only the first name of each font file, and one more that says "all there"
    common::fonts(&addons.join("Test_Data"));
    std::fs::write(addons.join("Test_Data").join("d9207.ttf"), "").unwrap();
    let wow = Wow::new(&addons.join("Test_Data"));
    let ns = wow.addon("Test");
    wow.run(&ns, &format!("got, failed = {{}}, {{}} link = ns.GnomeLink.New('TEST', {{ data = 'Test_Data', saved = {{}}, protocol = {protocol} }})
        function ask(name, data) link:Ask(name, data, function(d) got[#got + 1] = d end, function(r) failed[#failed + 1] = r end) end"));
    let running = Game { window: 1, minimized: false, width: 1920, program: Some(game.join("Wow.exe")), start: Some(SystemTime::now()) };
    let eye = Fake { wow: Arc::new(Mutex::new(wow)), games: Arc::new(Mutex::new(vec![running])), covered: Arc::default() };
    World { eye, ns, game, _home: home }
}

impl World {
    fn config(&self) -> Config {
        Config::new("TEST", "Test", &self.game).protocol(3)
    }

    fn open(&self, handler: impl Fn(Ask) + Send + Sync + 'static) -> Link {
        Link::with_eye(self.config(), self.eye.clone(), handler).unwrap()
    }

    fn run(&self, code: &str) {
        self.eye.wow.lock().unwrap().run(&self.ns, code);
    }

    fn get<T: mlua::FromLua>(&self, code: &str) -> T {
        self.eye.wow.lock().unwrap().get(code)
    }

    /// Plays until something is true, at most some seconds.
    fn until(&self, seconds: f32, mut good: impl FnMut() -> bool) -> bool {
        let (start, mut last) = (Instant::now(), Instant::now());
        while start.elapsed().as_secs_f32() < seconds {
            self.eye.wow.lock().unwrap().step(last.elapsed().as_secs_f64());
            last = Instant::now();
            if good() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(7));
        }
        false
    }
}

#[test]
fn state_events_and_questions() {
    let world = world(3);
    let link = world.open(|ask| match ask.name.as_str() {
        "slow" => {
            std::thread::sleep(Duration::from_millis(1500));
            ask.done(&json!("slow"))
        }
        "steps" => {
            ask.progress(&json!(1));
            std::thread::sleep(Duration::from_millis(900));
            ask.done(&json!(2))
        }
        "panic" => panic!("on purpose"),
        "no" => ask.fail("no_such_game"),
        _ => {}
    });
    assert!(world.until(3.0, || link.status() == Status::Connected), "{:?}", link.status());
    world.run("link:SetState(4, 5) link:Event(1) link:Event(2, 3)");
    let mut events = Vec::new();
    assert!(world.until(1.0, || {
        events.extend(link.events());
        link.state() == [4, 5] && events.len() == 2
    }));
    assert_eq!(events, [vec![1], vec![2, 3]]);
    world.run("ask('slow', {}) ask('steps', {}) ask('panic', {}) ask('no', {}) ask('forgotten', {})");
    // A slow answer must not hold up the keys.
    assert!(world.until(0.5, || false) == false);
    world.run("link:SetState(9)");
    assert!(world.until(0.3, || link.state() == [9]));
    assert!(world.until(12.0, || world.get::<i32>("#failed") == 3));
    assert_eq!(world.get::<String>("table.concat(got, ' ')"), "slow 1 2");
    assert_eq!(world.get::<String>("table.concat(failed, ' ')"), "failed no_such_game failed");
}

#[test]
fn every_status() {
    let world = world(3);
    let link = world.open(|_| {});
    let games = world.eye.games.clone();
    let is = |status| {
        let good = world.until(3.0, || link.status() == status);
        assert!(good, "{:?} instead of {status:?}", link.status());
    };
    is(Status::Connected);
    world.run("link:SetState(1)");
    assert!(world.until(1.0, || link.state() == [1]));
    *world.eye.covered.lock().unwrap() = true;
    assert!(world.until(2.0, || link.state().is_empty()), "keys count as released");
    is(Status::NotVisible);
    *world.eye.covered.lock().unwrap() = false;
    is(Status::Connected);
    games.lock().unwrap()[0].minimized = true;
    is(Status::Minimized);
    games.lock().unwrap()[0].minimized = false;
    let own = games.lock().unwrap()[0].program.replace(PathBuf::from(r"C:\Other\_retail_\Wow.exe"));
    is(Status::NoGame);
    games.lock().unwrap()[0].program = own;
    is(Status::Connected);
    std::fs::rename(world.game.join("Interface/AddOns/Test"), world.game.join("Interface/AddOns/Away")).unwrap();
    is(Status::AddonMissing);
    std::fs::rename(world.game.join("Interface/AddOns/Away"), world.game.join("Interface/AddOns/Test")).unwrap();
    world.run("link.protocol = 2");
    is(Status::AddonOld);
    assert!(link.state().is_empty(), "an old addon may mean something else");
    world.run("link.protocol = 4");
    is(Status::AppOld);
    world.run("link.protocol = 3 ns.GnomeLink.VERSION = 2");
    is(Status::AppOld);
}

#[test]
fn new_files_need_a_restart_of_the_game() {
    let world = world(3);
    world.eye.games.lock().unwrap()[0].start = Some(SystemTime::now() - Duration::from_secs(60));
    std::fs::remove_file(world.game.join("Interface/AddOns/Test_Data/d9207.ttf")).unwrap();
    // All names are there, only the last one is missing: no need to make 9000 files in a test
    for i in 1..9207 {
        let file = world.game.join(format!("Interface/AddOns/Test_Data/d{i:04}.ttf"));
        if i % 1023 != 1 {
            std::fs::write(file, "").unwrap();
        }
    }
    let link = world.open(|_| {});
    assert!(world.until(2.0, || link.status() == Status::RestartNeeded), "{:?}", link.status());
    world.eye.games.lock().unwrap()[0].start = Some(SystemTime::now());
    assert!(world.until(3.0, || link.status() == Status::Connected), "{:?}", link.status());
    drop(link);
    let link = world.open(|_| {}); // nothing new this time
    assert!(world.until(3.0, || link.status() == Status::Connected), "{:?}", link.status());
}

#[test]
fn the_line_is_found_in_any_place() {
    let world = world(3);
    world.run("for i, id in ipairs({ 'AAAA', 'BBBB', 'CCCC' }) do GnomeLinkRows[i + 1] = id end late = ns.GnomeLink.New('LATE', { data = 'Late', saved = {}, protocol = 3 }) late:SetState(77)");
    let mut config = world.config();
    config.id = *b"LATE";
    let link = Link::with_eye(config, world.eye.clone(), |_| {}).unwrap();
    assert!(world.until(3.0, || link.state() == [77]));
}

#[test]
fn an_answer_that_nobody_waits_for_is_dropped() {
    let world = world(3);
    let (send, receive) = mpsc::channel::<Ask>();
    let send = Mutex::new(send);
    let link = world.open(move |ask| send.lock().unwrap().send(ask).unwrap());
    world.run("ask('old', {})");
    let mut old = None;
    assert!(world.until(3.0, || {
        old = receive.try_recv().ok();
        old.is_some()
    }));
    world.run("link:SetShown(false) link:SetShown(true) ask('new', {})");
    let mut new = None;
    assert!(world.until(3.0, || {
        new = receive.try_recv().ok();
        new.is_some()
    }));
    new.unwrap().done(&json!("new"));
    old.unwrap().done(&json!("old"));
    assert!(world.until(3.0, || world.get::<i32>("#got") == 1));
    assert_eq!(world.get::<String>("got[1]"), "new");
    drop(link);
}
