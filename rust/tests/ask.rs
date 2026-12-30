mod common;
use common::Wow;
use gnomelink::line::{decode, Reader};
use gnomelink::reply::Sender;
use serde_json::{json, Value};
use std::io::Read;

const ID: &[u8; 4] = b"TEST";

struct Pair {
    wow: Wow,
    ns: mlua::Table,
    reader: Reader,
    sender: Sender,
    width: i32,
    _home: tempfile::TempDir,
}

fn start(width: i32) -> Pair {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("Test_Data");
    common::fonts(&folder);
    let wow = Wow::new(&folder);
    wow.lua.globals().set("width", width).unwrap();
    let ns = wow.addon("Test");
    wow.run(&ns, "got, failed, saved = {}, {}, {} link = ns.GnomeLink.New('TEST', { data = 'Test_Data', saved = saved })
        function ask(name, data) link:Ask(name, data, function(d) got[#got + 1] = d end, function(r) failed[#failed + 1] = r end) end");
    Pair { wow, ns, reader: Reader::default(), sender: Sender::new(folder), width, _home: home }
}

impl Pair {
    /// Plays for some seconds and answers what arrives.
    fn play(&mut self, seconds: f64, mut answer: impl FnMut(&Sender, u32, Value)) {
        for _ in 0..(seconds * 60.0) as usize {
            self.wow.step(1.0 / 60.0);
            let Some(line) = decode(&self.wow.row(0, self.width), ID) else { continue };
            if let Some((number, packed)) = self.reader.add(&line).message {
                let mut text = String::new();
                flate2::read::ZlibDecoder::new(&packed[..]).read_to_string(&mut text).unwrap();
                answer(&self.sender, number, serde_json::from_str(&text).unwrap());
            }
        }
    }
}

#[test]
fn question_and_answer() {
    let mut pair = start(1920);
    pair.wow.run(&pair.ns, "ask('games', { text = 'Gr\\195\\188\\195\\159e' })");
    let mut seen = Vec::new();
    pair.play(3.0, |sender, number, question| {
        seen.push(question);
        sender.send(number, &json!({"list": ["Ärger", "b"]}), true).unwrap();
    });
    assert_eq!(seen, [json!({"name": "games", "data": {"text": "Grüße"}})]);
    assert_eq!(pair.wow.get::<String>("got[1].list[1]"), "Ärger");
    assert_eq!(pair.wow.get::<i32>("#got * 10 + #failed"), 10);
}

#[test]
fn long_both_ways_in_a_narrow_window() {
    let mut pair = start(800);
    // random letters do not get smaller by packing
    pair.wow.run(&pair.ns, "local t = {} for i = 1, 3000 do t[i] = string.char(math.random(35, 90)) end long = table.concat(t) ask('echo', { text = long })");
    let mut back = String::new();
    let mut x = 7u32;
    for _ in 0..15000 {
        x = x.wrapping_mul(1103515245).wrapping_add(12345);
        back.push((35 + (x >> 16) % 55) as u8 as char);
    }
    let mut text = String::new();
    pair.play(12.0, |sender, number, question| {
        text = question["data"]["text"].as_str().unwrap().into();
        sender.send(number, &json!({"text": back}), true).unwrap();
    });
    assert_eq!(text, pair.wow.get::<String>("long"));
    assert_eq!(pair.wow.get::<String>("got[1].text"), back);
}

#[test]
fn progress_comes_before_the_end() {
    let mut pair = start(1920);
    pair.wow.run(&pair.ns, "link:Ask('x', {}, function(d, final) got[#got + 1] = d.n .. (final and '!' or '') end)");
    let mut open = None;
    pair.play(1.5, |sender, number, _| {
        sender.send(number, &json!({"n": 1}), false).unwrap();
        open = Some(number);
    });
    pair.sender.send(open.unwrap(), &json!({"n": 2}), true).unwrap();
    pair.play(3.0, |_, _, _| panic!("asked twice"));
    assert_eq!(pair.wow.get::<String>("table.concat(got, ' ')"), "1 2!");
}

#[test]
fn without_the_app_it_says_so_and_goes_on() {
    let mut pair = start(1920);
    pair.wow.run(&pair.ns, "ask('one', {}) ask('two', {}) ask('three', {})");
    let mut seen = 0;
    for _ in 0..11 * 60 {
        pair.wow.step(1.0 / 60.0); // nobody looks
    }
    assert_eq!(pair.wow.get::<String>("table.concat(failed, ' ')"), "no_app");
    pair.play(6.0, |sender, number, question| {
        seen += 1;
        sender.send(number, &json!({"was": question["name"]}), true).unwrap();
    });
    assert_eq!((seen, pair.wow.get::<String>("got[1].was .. got[2].was")), (2, "twothree".into()));
}

#[test]
fn font_names_go_round() {
    let mut pair = start(1920);
    pair.wow.run(&pair.ns, "saved.head, saved.part = 6137, 1022 ask('a', {}) ask('b', {})");
    pair.play(6.0, |sender, number, question| sender.send(number, &json!({"was": question["name"], "fill": "x"}), true).unwrap());
    assert_eq!(pair.wow.get::<String>("got[1].was .. got[2].was"), "ab");
    assert!(pair.wow.get::<i32>("saved.head") < 20);
}

#[test]
fn a_question_can_fail() {
    let mut pair = start(1920);
    pair.wow.run(&pair.ns, "ask('a', {}) ask('b', { text = 'x' })");
    pair.play(4.0, |sender, number, question| match question["name"].as_str() {
        Some("a") => sender.fail(number, "no_such_game").unwrap(),
        _ => sender.send(number, &json!({"text": (0..60000u64).map(|i| (i * i * 2654435761 >> 7 & 0xFFFF).to_string()).collect::<String>()}), true).unwrap(),
    });
    assert_eq!(pair.wow.get::<String>("table.concat(failed, ' ')"), "no_such_game too_large");
    pair.wow.run(&pair.ns, "ask('c', {}) link:SetShown(false) ask('d', {})");
    assert_eq!(pair.wow.get::<String>("table.concat(failed, ' ', 3)"), "off off");
}
