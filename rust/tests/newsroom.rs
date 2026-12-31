// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A recording of the Tap in the rundown of a stand-in newsroom system, over real sockets: offered, placed on a line, cued and
//! played. One test, because MOS (Media Object Server protocol) keeps one state for the program and the steps build on each
//! other. The catalogue and the player are stand-ins too; the Audio Tap has the test with the real catalogue.

mod stand_in;

use serde_json::{json, Value};
use stand_in::{done, inside, page, refused, until, Newsroom, TAP};
use std::sync::Mutex;
use wbs_mos::assets::{provide_player, ClipPlayer, PlayRequest, PlayerNow};
use wbs_plugin::reply::{json_error, json_reply};
use wbs_plugin::{Plugin, RouteResult};

const TAKE: &str = "019b7212-0000-7000-8000-00000000000a";
const UNTITLED: &str = "019b7212-0000-7000-8000-00000000000b";
const ROLLING: &str = "019b7212-0000-7000-8000-00000000000c";
const CLIP: &str = "019b7212-0000-7000-8000-0000000000c1";

static TITLE: Mutex<&str> = Mutex::new("Harbour & port");

/// A catalogue with three recordings. Its answers have a path and the name of a person, as the real ones do.
struct Catalogue;

impl Plugin for Catalogue {
    fn name(&self) -> &'static str {
        "stand-in catalogue"
    }

    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        let identifier = query.strip_prefix("uuid=").filter(|_| path == "/api/catalogue")?;
        if ![TAKE, UNTITLED, ROLLING].contains(&identifier) {
            return Some(Ok(json_error(404, "no such asset")));
        }
        let title = json!([{"value": {"kind": "main", "texts": [{"text": *TITLE.lock().unwrap()}]}, "may_leave": true}]);
        let checksum = if identifier == ROLLING { Value::Null } else { json!("ab".repeat(32)) };
        Some(Ok(json_reply(&json!({"uuid": identifier, "audio_sha256": checksum, "files": [{"path": "/home/secret-person/take.wav"}], "entries": {
            "titles": if identifier == UNTITLED { json!([]) } else { title },
            "people": [{"value": {"names": ["Secret Person"]}, "may_leave": false}],
            "formats": [{"value": {"duration": {"units": 96000, "rate": 48000}}, "may_leave": true}]}}))))
    }
}

/// A player that only writes down what it is asked.
#[derive(Default)]
struct Deck {
    calls: Vec<String>,
    now: PlayerNow,
    last: Option<PlayRequest>,
}

static DECK: Mutex<Deck> = Mutex::new(Deck { calls: Vec::new(), now: PlayerNow { identifier: None, is_playing: false }, last: None });

struct StandInPlayer;

impl ClipPlayer for StandInPlayer {
    fn load(&self, player: u64, request: &PlayRequest) -> Result<(), String> {
        let mut deck = DECK.lock().unwrap();
        deck.calls.push(format!("load {player}"));
        deck.now = PlayerNow { identifier: Some(request.identifier.clone()), is_playing: false };
        deck.last = Some(request.clone());
        Ok(())
    }
    fn play(&self, player: u64) -> Result<(), String> {
        let mut deck = DECK.lock().unwrap();
        deck.calls.push(format!("play {player}"));
        deck.now.is_playing = true;
        Ok(())
    }
    fn stop(&self, player: u64) -> Result<(), String> {
        let mut deck = DECK.lock().unwrap();
        deck.calls.push(format!("stop {player}"));
        deck.now.is_playing = false;
        Ok(())
    }
    fn now(&self, _player: u64) -> Result<PlayerNow, String> {
        Ok(DECK.lock().unwrap().now.clone())
    }
}

/// Gives what the player was asked since the last look.
fn calls() -> Vec<String> {
    std::mem::take(&mut DECK.lock().unwrap().calls)
}

fn action(name: &str, item: &str, is_armed: bool) -> Value {
    json!({"action": name, "ncs": stand_in::NEWSROOM, "roID": "SIX", "storyID": "A", "itemID": item, "arm": is_armed})
}

fn item(number: &str, object: &str, more: &str) -> String {
    format!("<item><itemID>{number}</itemID><objID>{object}</objID><mosID>{TAP}</mosID>{more}</item>")
}

fn control(item: &str, command: &str) -> String {
    format!("<roCtrl><roID>SIX</roID><storyID>A</storyID><itemID>{item}</itemID><command>{command}</command></roCtrl>")
}

/// The identifier of the one request that waits.
fn held() -> Value {
    let page = page();
    assert_eq!(page["held"].as_array().unwrap().len(), 1, "{page}");
    page["held"][0]["identifier"].clone()
}

#[test]
fn a_recording_goes_into_a_rundown_and_plays_from_its_line() {
    let folder = std::env::temp_dir().join(format!("wbs-mos-newsroom-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    wbs_plugin::register(&Catalogue);
    provide_player(Box::new(StandInPlayer));
    let newsroom = stand_in::start(&folder);
    publishes(&newsroom);
    protects_the_objects(&newsroom);
    shows_the_lines(&newsroom);
    holds_what_the_newsroom_asks(&newsroom);
    plays_only_for_a_person(&newsroom);
    follows_the_rundown(&newsroom);
    announces_what_works(&newsroom);
    withdraws(&newsroom);
    std::fs::remove_dir_all(&folder).unwrap();
}

fn publishes(newsroom: &Newsroom) {
    refused(409, "no title", json!({"action": "publish", "uuid": UNTITLED}));
    refused(409, "not finished", json!({"action": "publish", "uuid": ROLLING}));
    refused(409, "no such asset", json!({"action": "publish", "uuid": "019b7212-0000-7000-8000-00000000000d"}));
    refused(400, "UUID", json!({"action": "publish", "uuid": "take.wav"}));
    refused(400, "action", json!({"action": "publicise"}));
    let state = done(json!({"action": "publish", "uuid": TAKE}));
    assert_eq!(state["offers"], json!([{"uuid": TAKE, "kind": "recording", "title": "Harbour & port", "objDur": 96000, "objTB": 48000, "objRev": 1, "objAir": "READY"}]));
    until("the object at the newsroom", || newsroom.heard(&["<mosObj>", TAKE]).len() == 1);
    let object = newsroom.heard(&[TAKE]).remove(0);
    assert_eq!([inside(&object, "objSlug"), inside(&object, "objType"), inside(&object, "status")], ["Harbour &amp; port", "AUDIO", "NEW"]);
    // the same again sends nothing; a new title goes out
    done(json!({"action": "publish", "uuid": TAKE}));
    *TITLE.lock().unwrap() = "Harbour";
    done(json!({"action": "publish", "uuid": TAKE}));
    until("the new title", || newsroom.heard(&["<objRev>2</objRev>", "<objSlug>Harbour</objSlug>", "<status>UPDATED</status>"]).len() == 1);
    assert_eq!(newsroom.heard(&[TAKE]).len(), 2);

    let source = json!({"kind": "asset", "uuid": TAKE, "sample_rate": 48000});
    let piece = json!({"source": source, "first_sample": 100, "last_sample": 48099, "tracks": [1, 2]});
    done(json!({"action": "publish", "clip": {"schema": "wbs-virtual-clip/1", "uuid": CLIP, "name": "The gulls", "sample_rate": 48000, "pieces": [piece]}}));
    until("the clip at the newsroom", || newsroom.heard(&["<objSlug>The gulls</objSlug>", "<objDur>48000</objDur>"]).len() == 1);
    for message in newsroom.heard(&[]) {
        assert!(!message.to_lowercase().contains("secret") && !message.contains(".wav") && !message.contains("objPath"), "{message}");
    }
    assert!(newsroom.say(&format!("<mosReqObj><objID>{TAKE}</objID></mosReqObj>")).contains("<objSlug>Harbour</objSlug>"));
}

fn protects_the_objects(newsroom: &Newsroom) {
    for operation in ["UPDATE", "DELETE"] {
        let answer = newsroom.say(&format!("<mosReqObjAction operation=\"{operation}\" objID=\"{TAKE}\"><objSlug>Changed</objSlug></mosReqObjAction>"));
        assert_eq!(inside(&answer, "status"), "NACK", "{answer}");
    }
    for body in [json!({"object": {"objID": TAKE, "slug": "Changed"}}), json!({"remove_object": TAKE})] {
        assert!(wbs_plugin::route_post("/api/mos", &body.to_string()).unwrap().is_err(), "{body}");
    }
    // an object that somebody else made keeps its identifier
    newsroom.say(&format!("<mosReqObjAction operation=\"NEW\"><objID>{UNTITLED}</objID><objSlug>Theirs</objSlug></mosReqObjAction>"));
    let page = page();
    assert_eq!((page["offers"].as_array().unwrap().len(), &page["offers"][0]["title"]), (2, &json!("Harbour")));
}

fn shows_the_lines(newsroom: &Newsroom) {
    let items = [item("1", TAKE, ""), item("2", CLIP, "<itemEdStart>10</itemEdStart><itemEdDur>100</itemEdDur>"), item("3", TAKE, "<itemEdDur>96001</itemEdDur>"), item("4", "OTHER", "")].concat();
    let answer = newsroom.say(&format!("<roCreate><roID>SIX</roID><roSlug>SIX</roSlug><story><storyID>A</storyID>{items}</story><story><storyID>B</storyID>{}</story></roCreate>", item("1", TAKE, "")));
    assert_eq!(inside(&answer, "roStatus"), "OK");
    let lines = page()["lines"].clone();
    assert_eq!(lines.as_array().unwrap().len(), 4, "{lines}");
    assert_eq!([&lines[0]["uuid"], &lines[0]["title"], &lines[0]["problem"]], [&json!(TAKE), &json!("Harbour"), &Value::Null]);
    assert_eq!([&lines[1]["first_sample"], &lines[1]["last_sample"]], [&json!(10), &json!(109)]);
    assert!(lines[2]["problem"].is_string());
}

fn holds_what_the_newsroom_asks(newsroom: &Newsroom) {
    done(json!({"action": "player", "player": 1}));
    let status = |body: &str| inside(&newsroom.say(body), "roStatus").to_string();
    // a notification is taken; a command that is not carried out is not answered OK
    let cue = "<roItemCue><mosID>x</mosID><roID>SIX</roID><storyID>A</storyID><itemID>1</itemID><roEventType>Prompter</roEventType><roEventTime>2026-12-31T00:00:00</roEventTime></roItemCue>";
    assert_eq!(status(cue), "OK");
    let cued = held();
    assert_eq!(status(cue), "OK");
    assert_eq!(held(), cued, "the same again is one request");
    for command in ["EXECUTE", "PAUSE", "STOP"] {
        assert!(status(&control("1", command)).starts_with("held"), "{command}");
    }
    assert!(status(&control("3", "EXECUTE")).contains("part"), "a line that cannot be played");
    assert!(status(&control("", "EXECUTE")).contains("name the story and the item"), "a story with more items");
    assert!(status("<roCtrl><roID>SIX</roID><storyID>B</storyID><itemID/><command>READY</command></roCtrl>").starts_with("held"), "a story with one item");
    assert_eq!(status(&control("4", "EXECUTE")), "OK", "a line of somebody else, as before");
    assert_eq!(status(&control("1", "SIGNAL")), "OK");
    let waiting = page()["held"].clone();
    assert_eq!(waiting.as_array().unwrap().iter().map(|held| held["command"].as_str().unwrap()).collect::<Vec<_>>(), ["cue", "play", "pause", "stop", "cue"]);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(calls(), [""; 0], "nothing reached the player");
    for held in waiting.as_array().unwrap() {
        done(json!({"action": "refuse", "identifier": held["identifier"]}));
    }
    refused(409, "no such request", json!({"action": "confirm", "identifier": cued}));
    assert_eq!(calls(), [""; 0]);
}

fn plays_only_for_a_person(newsroom: &Newsroom) {
    refused(409, "arm", action("play", "1", false));
    refused(409, "part", action("cue", "3", false));
    refused(409, "not cued", action("stop", "1", true));
    // a cue that a person confirms gives no sound
    newsroom.say(&control("1", "READY"));
    done(json!({"action": "confirm", "identifier": held()}));
    assert_eq!((calls(), page()["lines"][0]["state"].clone()), (vec!["load 1".to_string()], json!("ready")));
    until("READY", || newsroom.statuses("1", "READY") == 1);
    refused(409, "cued", json!({"action": "withdraw", "uuid": TAKE}));
    refused(409, "cued", json!({"action": "player", "player": 2}));
    // the play needs ARM, and stays held without it
    newsroom.say(&control("1", "EXECUTE"));
    refused(409, "arm", json!({"action": "confirm", "identifier": held()}));
    done(json!({"action": "confirm", "identifier": held(), "arm": true}));
    assert_eq!(calls(), ["play 1"]);
    until("PLAY", || newsroom.statuses("1", "PLAY") == 1);
    refused(409, "plays", action("cue", "2", false));
    // the newsroom cannot stop it by itself either
    newsroom.say(&control("1", "STOP"));
    assert!(DECK.lock().unwrap().now.is_playing);
    done(json!({"action": "refuse", "identifier": held()}));
    done(action("pause", "1", true));
    done(action("play", "1", true));
    done(action("stop", "1", true));
    assert_eq!(calls(), ["stop 1", "play 1", "stop 1"], "a pause does not load again");
    until("STOP", || newsroom.statuses("1", "STOP") == 2);
    // a line plays its part of the clip, and its end is told
    done(action("play", "2", true));
    assert_eq!(calls(), ["load 1", "play 1"]);
    let last = DECK.lock().unwrap().last.clone().unwrap();
    assert_eq!((last.identifier.as_str(), last.part, last.clip.unwrap().0["name"].clone()), (CLIP, Some((10, 109)), json!("The gulls")));
    DECK.lock().unwrap().now.is_playing = false;
    until("the end", || newsroom.statuses("2", "STOP") == 1);
    assert_eq!(page()["lines"][1]["state"], "ready");
    // somebody else took the player: that is not stopped
    DECK.lock().unwrap().now = PlayerNow { identifier: Some("another".into()), is_playing: true };
    refused(409, "another recording", action("stop", "2", true));
    assert!(calls().is_empty() && DECK.lock().unwrap().now.is_playing);
    DECK.lock().unwrap().now = PlayerNow::default();
}

/// A person confirms what the page showed, not what the line became.
fn follows_the_rundown(newsroom: &Newsroom) {
    newsroom.say(&control("1", "EXECUTE"));
    let asked = held();
    let changed = format!("<roElementAction operation=\"REPLACE\"><roID>SIX</roID><element_target><storyID>A</storyID><itemID>1</itemID></element_target><element_source>{}</element_source></roElementAction>", item("1", CLIP, ""));
    assert_eq!(inside(&newsroom.say(&changed), "roStatus"), "OK");
    refused(409, "the rundown changed", json!({"action": "confirm", "identifier": asked, "arm": true}));
    assert!(calls().is_empty());
}

fn announces_what_works(newsroom: &Newsroom) {
    let answer = newsroom.say("<reqMachInfo/>");
    for profile in 0..8 {
        let word = if profile == 6 { "NO" } else { "YES" };
        assert!(answer.contains(&format!("<mosProfile number=\"{profile}\">{word}</mosProfile>")), "{answer}");
    }
    // why not 6: an item of another Tap, in an order of the newsroom system, is not copied from that Tap
    let far = "<roCreate><roID>FAR</roID><story><storyID>A</storyID><item><itemID>1</itemID><objID>FAR1</objID><mosID>wbs.other.mos</mosID><objPaths><objPath>http://192.0.2.7/mos/media/clip.wav</objPath></objPaths></item></story></roCreate>";
    newsroom.say(far);
    until("the refused copy", || wbs_mos::status("")["ncs"]["transfers"][0]["state"] == "failed");
}

fn withdraws(newsroom: &Newsroom) {
    done(json!({"action": "withdraw", "uuid": TAKE}));
    until("DELETED", || newsroom.heard(&[TAKE, "<status>DELETED</status>"]).len() == 1);
    refused(409, "not offered", json!({"action": "withdraw", "uuid": TAKE}));
    assert!(page()["lines"].as_array().unwrap().iter().all(|line| line["uuid"] != TAKE));
}
