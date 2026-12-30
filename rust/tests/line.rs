mod common;
use common::Wow;
use gnomelink::line::{decode, version, Reader};

const ID: &[u8; 4] = b"TEST";
const NEW: &str = "link = ns.GnomeLink.New('TEST', { data = 'Test_Data', saved = {}, protocol = 3 })";

fn start() -> (Wow, mlua::Table) {
    let wow = Wow::new(&std::env::temp_dir());
    let ns = wow.addon("Test");
    wow.run(&ns, NEW);
    (wow, ns)
}

#[test]
fn state_arrives() {
    let (wow, ns) = start();
    wow.run(&ns, "link:SetState(1, 513, 65535)");
    wow.step(0.016);
    let line = decode(&wow.row(0, 1920), ID).expect("a line");
    assert_eq!((line.addon, &line.state[..], line.picture), (3, &[1, 513, 65535][..], 0));
    assert!(decode(&wow.row(0, 1920), b"ELSE").is_none(), "someone else's line");
    assert!(decode(&wow.row(1, 1920), ID).is_none(), "no line there");
}

#[test]
fn every_event_arrives_once() {
    let (wow, ns) = start();
    let mut reader = Reader::default();
    wow.step(0.016);
    assert!(reader.add(&decode(&wow.row(0, 1920), ID).unwrap()).restarted);
    let mut got = Vec::new();
    for frame in 0..240 {
        if frame == 5 {
            wow.run(&ns, "for i = 1, 60 do link:Event(i, 7, 9) end link:Event()");
        }
        wow.step(0.016);
        let news = reader.add(&decode(&wow.row(0, 1920), ID).unwrap());
        assert!(!news.restarted);
        got.extend(news.events);
        reader.add(&decode(&wow.row(0, 1920), ID).unwrap()).events.is_empty().then_some(()).expect("the same line twice");
    }
    let mut wanted: Vec<Vec<u16>> = (1..=60).map(|i| vec![i, 7, 9]).collect();
    wanted.push(vec![]);
    assert_eq!(got, wanted);
}

#[test]
fn after_a_reload_old_events_stay_old() {
    let mut reader = Reader::default();
    for round in 0..2 {
        let (wow, ns) = start();
        wow.run(&ns, &format!("math.randomseed({round}) link.session = {} link:Event(1)", round + 1));
        wow.step(0.016);
        let news = reader.add(&decode(&wow.row(0, 1920), ID).unwrap());
        assert!(news.restarted && news.events.is_empty());
    }
}

#[test]
fn a_damaged_line_is_ignored() {
    let (wow, ns) = start();
    wow.run(&ns, "link:SetState(5)");
    wow.step(0.016);
    let good = wow.row(0, 1920);
    for cell in 0..40 {
        let mut bad = good.clone();
        bad[(cell * 2 + 1) * 4] ^= 64;
        assert!(decode(&bad, ID).is_none(), "cell {cell}");
        assert!(matches!(version(&bad, ID), None | Some(1)), "cell {cell} looks like another version");
    }
    assert!(decode(&good[..64], ID).is_none(), "too narrow");
    assert!(decode(&vec![255; good.len()], ID).is_none());
}

#[test]
fn two_addons_have_two_lines() {
    let (wow, _) = start();
    let other = wow.addon("Other");
    wow.run(&other, "two = ns.GnomeLink.New('ELSE', { data = 'Else_Data', saved = {} }) two:SetState(8)");
    wow.step(0.016);
    assert!(decode(&wow.row(0, 1920), ID).is_some());
    assert_eq!(decode(&wow.row(1, 1920), b"ELSE").unwrap().state, [8]);
    wow.run(&other, "two:SetShown(false)");
    wow.step(0.016);
    assert!(decode(&wow.row(1, 1920), b"ELSE").is_none());
}
