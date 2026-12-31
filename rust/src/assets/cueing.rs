// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Cues and plays the lines of the rundowns, only when a person asks: with the keys of the page, or by confirming what a
//! newsroom system asked (holding.rs). One line is cued at one time, in the player that a person chose.
//!
//! What can change the sound needs ARM, as the parameters that are on air do (the change log of wbs-plugin: `"arm": true`).
//! A player that plays is never loaded again: somebody stops it first.

use super::holding::{Command, Held};
use super::lines::{self, Line, Place};
use super::player::{player, PlayRequest};
use super::{Failure, Offer};
use crate::{event, lock, state};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// The time between two looks at a player that plays, and the most looks in a row that it may leave without an answer.
const LOOK: Duration = Duration::from_millis(250);
const MOST_UNANSWERED: u32 = 40;

/// The states of a cued line, for the page.
const READY: &str = "ready";
const PLAYING: &str = "playing";
const PAUSED: &str = "paused";

/// The line that is cued.
#[derive(Clone, Debug)]
struct Cued {
    place: Place,
    player: u64,
    request: PlayRequest,
    state: &'static str,
    /// The number of the last start. Why: the look of an earlier start must not report this one.
    start: u64,
}

static CUED: Mutex<Option<Cued>> = Mutex::new(None);
/// One request of a person at a time. Why: a load takes a while, and a second key must not come between its steps.
static ACTING: Mutex<()> = Mutex::new(());

/// Gives the place and the state of the cued line.
pub(super) fn cued() -> Option<(Place, &'static str)> {
    lock(&CUED).as_ref().map(|cued| (cued.place.clone(), cued.state))
}

/// Tells whether a line has this recording or clip cued.
pub(super) fn is_cued(identifier: &str) -> bool {
    lock(&CUED).as_ref().is_some_and(|cued| cued.request.identifier == identifier)
}

/// Refuses a command that can change the sound when ARM is missing.
pub(super) fn check_armed(command: Command, is_armed: bool) -> Result<(), String> {
    if command == Command::Cue || is_armed {
        return Ok(());
    }
    Err(format!("{} can put sound on air or take it off: send \"arm\": true", command.name()))
}

/// Keeps which player the lines use.
pub(super) fn choose_player(number: Option<u64>) -> Result<(), Failure> {
    let _acting = lock(&ACTING);
    if lock(&CUED).is_some() {
        return Err(Failure::Refused("a line is cued: stop it before another player is chosen".into()));
    }
    let mut current = state();
    current.cue_player = number;
    current.save();
    Ok(())
}

/// Tells the newsroom system of the line what it does now (roElementStat).
fn tell(place: &Place, object_id: &str, status: &str) {
    let Some(newsroom) = &place.newsroom else { return };
    let message = json!({"ncs": newsroom, "roID": place.running_order, "storyID": place.story, "itemID": place.item, "objID": object_id, "status": status});
    if let Err(why) = crate::handle::send_status(&message) {
        event(format!("the status of a line to {newsroom}: {why}"));
    }
}

/// Makes the request for the player.
fn request_of(line: &Line) -> Result<PlayRequest, String> {
    let part = line.part.clone()?;
    let offer = state().offers.get(&line.object_id).cloned().ok_or("it is not offered any more")?;
    let clip = match offer {
        Offer::Recording => None,
        Offer::Clip { clip, nested } => Some((clip, nested)),
    };
    Ok(PlayRequest { identifier: line.object_id.clone(), clip, part })
}

/// Loads the line into the chosen player.
fn cue(line: &Line) -> Result<(), String> {
    let number = state().cue_player.ok_or("no player is chosen for the lines of the rundowns")?;
    let request = request_of(line)?;
    if player().now(number)?.is_playing {
        return Err(format!("player {number} plays: stop it first"));
    }
    // from here on the player does not have the line that was cued before
    *lock(&CUED) = None;
    player().load(number, &request)?;
    *lock(&CUED) = Some(Cued { place: line.place.clone(), player: number, request, state: READY, start: 0 });
    tell(&line.place, &line.object_id, "READY");
    Ok(())
}

/// Gives the cued line when it is `line` as it is now, and the player still has it.
fn still_cued(line: &Line) -> Result<Option<Cued>, String> {
    let request = request_of(line)?;
    let Some(cued) = lock(&CUED).clone().filter(|cued| cued.place == line.place && cued.request == request) else { return Ok(None) };
    let now = player().now(cued.player)?;
    Ok(Some(cued).filter(|cued| now.identifier.as_ref() == Some(&cued.request.identifier)))
}

/// Plays the line, loaded first when it is not.
fn play(line: &Line) -> Result<(), String> {
    static STARTS: AtomicU64 = AtomicU64::new(0);
    if still_cued(line)?.is_none() {
        cue(line)?;
    }
    let (number, start) = {
        let mut cued = lock(&CUED);
        let cued = cued.as_mut().ok_or("the line is not cued any more")?;
        if cued.state == PLAYING {
            return Ok(());
        }
        cued.start = STARTS.fetch_add(1, Ordering::Relaxed) + 1;
        (cued.player, cued.start)
    };
    player().play(number)?;
    set_state(start, PLAYING);
    tell(&line.place, &line.object_id, "PLAY");
    wbs_common::spawn_named("mos-line", move || watch(start));
    Ok(())
}

/// Changes the state of the start with this number. Gives the line when it is still that one.
fn set_state(start: u64, state: &'static str) -> Option<Cued> {
    let mut cued = lock(&CUED);
    let cued = cued.as_mut().filter(|cued| cued.start == start)?;
    cued.state = state;
    Some(cued.clone())
}

/// Looks at the player until the line ends, and tells the newsroom system then.
fn watch(start: u64) {
    let mut unanswered = 0;
    while unanswered < MOST_UNANSWERED {
        std::thread::sleep(LOOK);
        let Some(cued) = lock(&CUED).clone().filter(|cued| cued.start == start && cued.state == PLAYING) else { return };
        match player().now(cued.player) {
            Ok(now) if now.is_playing && now.identifier.as_ref() == Some(&cued.request.identifier) => unanswered = 0,
            Ok(_) => {
                // a person can have stopped it meanwhile, and that is told already
                let _acting = lock(&ACTING);
                if lock(&CUED).as_ref().is_some_and(|cued| cued.start == start && cued.state == PLAYING) {
                    set_state(start, READY);
                    tell(&cued.place, &cued.request.identifier, "STOP");
                }
                return;
            }
            Err(_) => unanswered += 1,
        }
    }
    event("the player of the lines does not answer: what the line does is not known".into());
}

/// Stops the cued line. A pause keeps it, so that a play goes on from there.
fn stop(place: &Place, is_pause: bool) -> Result<(), String> {
    let cued = lock(&CUED).clone().filter(|cued| cued.place == *place).ok_or("this line is not cued")?;
    if player().now(cued.player)?.identifier.as_ref() != Some(&cued.request.identifier) {
        *lock(&CUED) = None;
        return Err(format!("player {} has another recording now: it goes on", cued.player));
    }
    player().stop(cued.player)?;
    let mut now = lock(&CUED);
    if is_pause {
        now.iter_mut().for_each(|cued| cued.state = PAUSED);
    } else {
        *now = None;
    }
    drop(now);
    // MOS has no word for a pause
    tell(place, &cued.request.identifier, "STOP");
    Ok(())
}

/// Does `command` for the line at `place`.
pub(super) fn carry_out(command: Command, place: &Place) -> Result<(), Failure> {
    let _acting = lock(&ACTING);
    Ok(match command {
        Command::Cue => cue(&lines::find(place)?),
        Command::Play => play(&lines::find(place)?),
        // by the place alone: a line that left the rundown can still be stopped
        Command::Pause => stop(place, true),
        Command::Stop => stop(place, false),
    }?)
}

/// Does what a newsroom system asked, after a person confirmed it. The line must have the object that it had then.
pub(super) fn confirm(held: &Held) -> Result<(), Failure> {
    let starts = matches!(held.command, Command::Cue | Command::Play);
    if starts && lines::find(&held.place)?.object_id != held.object_id {
        return Err(Failure::Refused("the rundown changed: the line has another object now".into()));
    }
    carry_out(held.command, &held.place)
}
