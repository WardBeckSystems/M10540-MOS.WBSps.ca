// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The recordings of the Tap in a newsroom's rundown: a finished recording or a virtual clip becomes a MOS (Media Object
//! Server protocol) object, and the line of a rundown that has the object can be cued and played
//! (WardBeckSystems/WBSps.ca-Site-building-tools#167).
//!
//! - **The identifier.** The objID of the object is the UUID (Universally Unique Identifier) of the recording or clip.
//!   So each leads to the other without a table, also after a restart.
//! - **What goes out.** The title, the length, the sample rate, and READY. They come from the asset catalogue, the name of a
//!   clip from its record. No path, no `<objPaths>` and no name of a person that the catalogue holds back.
//! - **Nothing is guessed.** A recording with no title, no length or no checksum (it is not finished) is refused.
//! - **A cue from outside is held.** A message of a newsroom system never loads, starts or stops anything. It waits until
//!   a person confirms it here (holding.rs).
//!
//! library.rs asks the catalogue, clip.rs reads the record of a virtual clip, offers.rs makes the objects, lines.rs finds
//! the lines, holding.rs keeps what waits, player.rs is the join with the player, cueing.rs does what a person asks.
//!
//! ```text
//! GET  /api/mos/assets     {player, offers: [{uuid, kind, title, objDur, objTB, objRev, objAir}], lines: [{ncs, roID,
//!                          storyID, itemID, uuid, title, first_sample, last_sample, problem, state}], held: [{identifier,
//!                          command, ncs, roID, storyID, itemID, uuid, title, asked_time, expires_seconds}]}
//! POST /api/mos/assets     {"action": …}, and the answer is the new state:
//!   publish    uuid | clip (+ clips: those that are in it)     again: what changed in the catalogue goes out
//!   withdraw   uuid                                            the newsroom systems hear DELETED; the recording stays
//!   player     player: 1 … | null                              the player that the lines use; null: none
//!   cue        ncs?, roID, storyID, itemID                     loads the line; without ncs: a running order of the Tap
//!   play | pause | stop    the same, and arm: true             play loads the line first when it is not loaded
//!   confirm    identifier, and arm: true for all but a cue     does what a newsroom system asked
//!   refuse     identifier
//! ```
//! 400: a wrong request. 409: it cannot be done, with the reason.

mod clip;
mod cueing;
mod holding;
mod library;
mod lines;
mod offers;
mod player;

pub(crate) use lines::asked;
pub(crate) use offers::{refuse_offered, Offer};
pub use player::{provide_player, ClipPlayer, PlayRequest, PlayerNow};

use crate::state;
use lines::Place;
use serde_json::{json, Map, Value};
use wbs_plugin::reply::{json_error, json_reply, loads_object, Reply};

/// Why a request was not done.
#[derive(Debug, PartialEq)]
pub(crate) enum Failure {
    /// The request itself is wrong.
    Wrong(String),
    /// It is right, and cannot be done.
    Refused(String),
}

/// Most reasons are of this kind.
impl From<String> for Failure {
    fn from(reason: String) -> Failure {
        Failure::Refused(reason)
    }
}

pub(crate) fn wrong(reason: &str) -> Failure {
    Failure::Wrong(reason.into())
}

/// Gives the UUID in `text` in its one written form, or None when it is not one.
pub(crate) fn identifier_of(text: &str) -> Option<String> {
    let text = text.trim().to_ascii_lowercase();
    let is_right = text.len() == 36
        && text.bytes().enumerate().all(|(place, byte)| match place {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
        && text.bytes().any(|byte| !matches!(byte, b'0' | b'-'));
    is_right.then_some(text)
}

/// Gives the state: what is offered, the lines that have it, and what waits for a person. It asks no other part of the Tap.
pub(crate) fn status() -> Value {
    let cued = cueing::cued();
    let lines: Vec<Value> = lines::all()
        .into_iter()
        .map(|line| {
            let state = cued.as_ref().filter(|(place, _)| *place == line.place).map_or("", |(_, state)| *state);
            line.to_json(state)
        })
        .collect();
    json!({"player": state().cue_player, "offers": offers::list(), "lines": lines, "held": holding::list()})
}

/// Reads which player the lines use, and keeps it.
fn choose_player(fields: &Map<String, Value>) -> Result<(), Failure> {
    let chosen = match fields.get("player") {
        Some(Value::Null) => None,
        Some(value) => Some(value.as_u64().filter(|number| (1..=64).contains(number)).ok_or_else(|| wrong("player is the number of a player of recordings, or null"))?),
        None => return Err(wrong("player is the number of a player of recordings, or null")),
    };
    cueing::choose_player(chosen)
}

/// Does what a person decided about a held request.
fn decide(fields: &Map<String, Value>, is_confirmed: bool, is_armed: bool) -> Result<(), Failure> {
    let identifier = fields.get("identifier").and_then(Value::as_u64).ok_or_else(|| wrong("identifier is that of a held request"))?;
    if !is_confirmed {
        return Ok(holding::take(identifier, |_| Ok(())).map(|_| ())?);
    }
    // it stays held when ARM is missing, so that the page can ask again
    let held = holding::take(identifier, |held| cueing::check_armed(held.command, is_armed))?;
    cueing::confirm(&held)
}

/// Does POST /api/mos/assets.
fn act(fields: &Map<String, Value>) -> Result<(), Failure> {
    let is_armed = fields.get("arm") == Some(&json!(true));
    match fields.get("action").and_then(Value::as_str).unwrap_or_default() {
        "publish" => offers::publish(fields),
        "withdraw" => offers::withdraw(fields),
        "player" => choose_player(fields),
        "confirm" => decide(fields, true, is_armed),
        "refuse" => decide(fields, false, is_armed),
        action => {
            let command = holding::Command::named(action).ok_or_else(|| wrong("action is publish, withdraw, player, cue, play, pause, stop, confirm or refuse"))?;
            cueing::check_armed(command, is_armed)?;
            cueing::carry_out(command, &Place::from_json(fields)?)
        }
    }
}

/// Answers POST /api/mos/assets.
pub(crate) fn post(body: &str) -> Reply {
    match loads_object(body).map_err(Failure::Wrong).and_then(|fields| act(&fields)) {
        Ok(()) => json_reply(&status()),
        Err(Failure::Wrong(reason)) => json_error(400, &reason),
        Err(Failure::Refused(reason)) => json_error(409, &reason),
    }
}

#[cfg(test)]
mod tests {
    use super::identifier_of;

    #[test]
    fn an_identifier_has_one_written_form() {
        let written = "019b7212-0000-7000-8000-00000000000a";
        assert_eq!(identifier_of(&format!(" {} ", written.to_uppercase())).as_deref(), Some(written));
        for text in ["", "WBS00000001", "019b7212-0000-7000-8000-00000000000", "019b7212x0000-7000-8000-00000000000a", "00000000-0000-0000-0000-000000000000"] {
            assert_eq!(identifier_of(text), None, "{text}");
        }
    }
}
