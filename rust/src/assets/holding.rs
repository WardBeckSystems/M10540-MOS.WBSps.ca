// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What newsroom systems asked of the lines, held until a person confirms or refuses it.
//!
//! The rules are those of CONFIRM ON THE TAP (host/src/confirm.rs of the Audio Tap): a request waits at most five minutes, at
//! most eight wait at one time, and the same one again keeps one entry. Nothing is kept over a restart.

use super::lines::{Line, Place};
use crate::{event, lock};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a request waits for a person.
const LIFE: Duration = Duration::from_secs(300);
/// The most requests that wait at one time. Why: a caller must not bury the real one.
const MOST_WAITING: usize = 8;

/// What can be done with a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Command {
    /// Loads the line. It gives no sound.
    Cue,
    Play,
    Pause,
    Stop,
}

impl Command {
    /// Gives the command with this name in the API (Application Programming Interface).
    pub(super) fn named(name: &str) -> Option<Command> {
        [Command::Cue, Command::Play, Command::Pause, Command::Stop].into_iter().find(|command| command.name() == name)
    }

    /// Gives the command that a word of roCtrl asks for. SIGNAL is an indication with no meaning of its own: None.
    pub(super) fn of_newsroom(word: &str) -> Option<Command> {
        match word {
            "READY" => Some(Command::Cue),
            "EXECUTE" => Some(Command::Play),
            "PAUSE" => Some(Command::Pause),
            "STOP" => Some(Command::Stop),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Command::Cue => "cue",
            Command::Play => "play",
            Command::Pause => "pause",
            Command::Stop => "stop",
        }
    }
}

/// One request that waits.
#[derive(Clone, Debug)]
pub(super) struct Held {
    identifier: u64,
    pub command: Command,
    pub place: Place,
    /// The object that the line had. Why: a rundown changes, and a person confirms what the page showed.
    pub object_id: String,
    title: String,
    since: Instant,
    /// Seconds since 1970, for the page.
    asked_time: f64,
}

#[derive(Default)]
struct Desk {
    waiting: Vec<Held>,
    last_identifier: u64,
}

static DESK: Mutex<Desk> = Mutex::new(Desk { waiting: Vec::new(), last_identifier: 0 });

impl Desk {
    fn prune(&mut self, now: Instant) {
        self.waiting.retain(|held| now.saturating_duration_since(held.since) < LIFE);
    }

    fn hold(&mut self, command: Command, line: &Line, now: Instant, time: f64) -> Result<bool, String> {
        self.prune(now);
        if self.waiting.iter().any(|held| held.command == command && held.place == line.place && held.object_id == line.object_id) {
            return Ok(false);
        }
        if self.waiting.len() >= MOST_WAITING {
            return Err("too many requests wait for a person at the Tap already".into());
        }
        // from the clock on, so that a page from before a restart cannot confirm another request with its number
        self.last_identifier = (self.last_identifier + 1).max((time * 1000.0) as u64);
        self.waiting.push(Held { identifier: self.last_identifier, command, place: line.place.clone(), object_id: line.object_id.clone(), title: line.title.clone(), since: now, asked_time: time });
        Ok(true)
    }

    fn take(&mut self, identifier: u64, now: Instant, check: impl FnOnce(&Held) -> Result<(), String>) -> Result<Held, String> {
        self.prune(now);
        let place = self.waiting.iter().position(|held| held.identifier == identifier).ok_or("no such request waits: it was decided, or it waited longer than five minutes")?;
        check(&self.waiting[place])?;
        Ok(self.waiting.remove(place))
    }
}

/// Holds a command for `line`.
pub(super) fn hold(command: Command, line: &Line) -> Result<(), String> {
    let is_new = lock(&DESK).hold(command, line, Instant::now(), wbs_common::now_seconds())?;
    if is_new {
        event(format!("{} of a line waits for a person: {} {}/{}", command.name(), line.place.running_order, line.place.story, line.place.item));
    }
    Ok(())
}

/// Takes the request out, when `check` lets it go.
pub(super) fn take(identifier: u64, check: impl FnOnce(&Held) -> Result<(), String>) -> Result<Held, String> {
    lock(&DESK).take(identifier, Instant::now(), check)
}

/// Gives what waits, the oldest first.
pub(super) fn list() -> Vec<Value> {
    let now = Instant::now();
    let mut desk = lock(&DESK);
    desk.prune(now);
    let show = |held: &Held| {
        let mut value = held.place.to_json();
        value["identifier"] = json!(held.identifier);
        value["command"] = json!(held.command.name());
        value["uuid"] = json!(held.object_id);
        value["title"] = json!(held.title);
        value["asked_time"] = json!(held.asked_time);
        value["expires_seconds"] = json!(LIFE.saturating_sub(now.saturating_duration_since(held.since)).as_secs());
        value
    };
    desk.waiting.iter().map(show).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(item: usize) -> Line {
        super::super::lines::Line::for_test(&item.to_string())
    }

    #[test]
    fn holds_a_few_for_a_time() {
        let (mut desk, start) = (Desk::default(), Instant::now());
        for item in 0..MOST_WAITING {
            assert_eq!(desk.hold(Command::Play, &line(item), start, 1.0), Ok(true));
        }
        assert_eq!(desk.hold(Command::Play, &line(0), start, 1.0), Ok(false), "the same again");
        assert!(desk.hold(Command::Play, &line(99), start, 1.0).is_err(), "one too many");
        let first = desk.waiting[0].identifier;
        assert!(desk.take(first, start, |_| Err("no".into())).is_err());
        assert_eq!(desk.take(first, start, |_| Ok(())).unwrap().place.item, "0");
        assert!(desk.take(first, start, |_| Ok(())).is_err(), "one time only");
        assert!(desk.take(first + 1, start + LIFE, |_| Ok(())).is_err(), "too late");
        assert_eq!(desk.hold(Command::Play, &line(99), start + LIFE, 1.0), Ok(true));
    }

    #[test]
    fn a_number_is_not_used_again_after_a_restart() {
        let mut desk = Desk::default();
        desk.hold(Command::Cue, &line(1), Instant::now(), 1_798_000_000.5).unwrap();
        assert_eq!(desk.waiting[0].identifier, 1_798_000_000_500);
    }
}
