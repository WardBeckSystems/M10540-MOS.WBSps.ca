// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A stand-in for a newsroom system, inside the test program: it takes the messages of the Tap on one free port, answers each,
//! and sends its own. It speaks MOS (Media Object Server protocol) 2.8.5 with its own few lines, not with the code under test.
//! It is not one of the real systems and says nothing about them.
//!
//! The Audio Tap uses this file too, for the test with the real catalogue.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_plugin::reply::Reply;

pub const TAP: &str = "wbs.test.mos";
pub const NEWSROOM: &str = "newsroom.test";
const ROUTE: &str = "/api/mos/assets";

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Waits up to five seconds for `test` to hold.
#[track_caller]
pub fn until(what: &str, test: impl Fn() -> bool) {
    let start = Instant::now();
    while !test() {
        assert!(start.elapsed() < Duration::from_secs(5), "waited for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Two bytes for each character, the high one first.
fn encode(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

/// Reads one message, up to `</mos>`. None: the other end closed.
fn read_message(stream: &mut TcpStream) -> Option<String> {
    let mut text = String::new();
    let mut character = [0u8; 2];
    while !text.ends_with("</mos>") {
        stream.read_exact(&mut character).ok()?;
        text.push(char::from_u32(u32::from(u16::from_be_bytes(character))).unwrap_or('?'));
    }
    Some(text)
}

/// Gives what is between `<name>` and `</name>`, the first time.
pub fn inside<'text>(text: &'text str, name: &str) -> &'text str {
    text.split_once(&format!("<{name}>")).and_then(|(_, rest)| rest.split_once(&format!("</{name}>"))).map_or("", |(inside, _)| inside)
}

fn wrap(message_id: &str, body: &str) -> String {
    format!("<mos><mosID>{TAP}</mosID><ncsID>{NEWSROOM}</ncsID><messageID>{message_id}</messageID>{body}</mos>")
}

pub struct Newsroom {
    pub port: u16,
    received: Arc<Mutex<Vec<String>>>,
    /// The ports of the Tap: lower and upper.
    tap: (u16, u16),
    next: std::cell::Cell<u32>,
}

impl Newsroom {
    pub fn open(tap_lower: u16, tap_upper: u16) -> Newsroom {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let kept = received.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let kept = kept.clone();
                std::thread::spawn(move || take(stream, &kept));
            }
        });
        Newsroom { port, received, tap: (tap_lower, tap_upper), next: std::cell::Cell::new(1) }
    }

    /// Sends `body` to the Tap and gives its answer.
    pub fn say(&self, body: &str) -> String {
        let port = if body.starts_with("<ro") { self.tap.1 } else { self.tap.0 };
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        self.next.set(self.next.get() + 1);
        stream.write_all(&encode(&wrap(&self.next.get().to_string(), body))).unwrap();
        read_message(&mut stream).expect("the Tap answers")
    }

    /// The messages of the Tap that have all these texts.
    pub fn heard(&self, texts: &[&str]) -> Vec<String> {
        self.received.lock().unwrap().iter().filter(|message| texts.iter().all(|text| message.contains(text))).cloned().collect()
    }

    /// How many statuses of this item came with this word.
    pub fn statuses(&self, item: &str, word: &str) -> usize {
        self.heard(&["<roElementStat element=\"ITEM\">", &format!("<itemID>{item}</itemID>"), &format!("<status>{word}</status>")]).len()
    }
}

/// Takes the messages of one connection and answers each.
fn take(mut stream: TcpStream, kept: &Mutex<Vec<String>>) {
    while let Some(message) = read_message(&mut stream) {
        let answer = if message.contains("<roElementStat") { "<roAck><roID>R</roID><roStatus>OK</roStatus></roAck>" } else { "<mosAck><status>ACK</status></mosAck>" };
        let answer = wrap(inside(&message, "messageID"), answer);
        kept.lock().unwrap().push(message);
        if stream.write_all(&encode(&answer)).is_err() {
            return;
        }
    }
}

/// Gives the environment of MOS ports and files of its own, and starts it with the stand-in as its one newsroom system.
pub fn start(folder: &std::path::Path) -> Newsroom {
    let (lower, upper) = (free_port(), free_port());
    for (name, value) in [("LOWER", lower), ("UPPER", upper), ("QUERY", free_port()), ("WEBSOCKET", free_port())] {
        std::env::set_var(format!("WBS_MOS_{name}"), value.to_string());
    }
    std::env::set_var("WBS_MOS_FILE", folder.join("mos.json"));
    std::env::set_var("WBS_MOS_MEDIA", folder.join("media"));
    let newsroom = Newsroom::open(lower, upper);
    wbs_mos::plug();
    wbs_mos::start();
    until("the listeners", || wbs_mos::link::serving().iter().filter(|(_, served)| *served).count() == 4);
    settle(json!({"settings": {"mos_id": TAP}}));
    settle(json!({"peer": {"name": "desk", "host": "127.0.0.1", "role": "ncs", "id": NEWSROOM, "lower": newsroom.port, "upper": newsroom.port, "query": newsroom.port, "heartbeat_seconds": 0}}));
    newsroom
}

fn settle(body: Value) {
    let (status, answer) = answer(wbs_plugin::route_post("/api/mos", &body.to_string()));
    assert_eq!(status, 200, "{answer}");
}

/// Reads the answer of a route.
pub fn answer(result: Option<wbs_plugin::RouteResult>) -> (u16, Value) {
    match result.expect("a route").expect("an answer") {
        Reply::Json(status, body) => (status, serde_json::from_slice(&body).unwrap()),
        _ => panic!("no JSON (JavaScript Object Notation) answer"),
    }
}

/// What the page reads.
pub fn page() -> Value {
    answer(wbs_plugin::route_get(ROUTE, "")).1
}

/// A key of the page. Gives the status and the answer.
pub fn key(body: Value) -> (u16, Value) {
    answer(wbs_plugin::route_post(ROUTE, &body.to_string()))
}

/// A key that must work. Gives the new state.
#[track_caller]
pub fn done(body: Value) -> Value {
    let (status, answer) = key(body);
    assert_eq!(status, 200, "{answer}");
    answer
}

/// A key that must be refused with this status and a reason that has `reason` in it.
#[track_caller]
pub fn refused(status: u16, reason: &str, body: Value) {
    let (given, answer) = key(body);
    assert!(given == status && answer["error"].as_str().is_some_and(|text| text.contains(reason)), "{given} {answer}");
}
