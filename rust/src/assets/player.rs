// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The join with the player of finished recordings: one small trait, and one adapter for the route of the Audio Tap.

use serde_json::{json, Value};
use std::sync::OnceLock;
use wbs_plugin::reply::Reply;

/// What a player is asked to load.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayRequest {
    /// The UUID (Universally Unique Identifier) of the recording or of the clip.
    pub identifier: String,
    /// The record of the virtual clip, and those of the clips in it. None: it is a recording.
    pub clip: Option<(Value, Vec<Value>)>,
    /// The first and the last sample, both included. None: all of it.
    pub part: Option<(u64, u64)>,
}

/// What a player has and does now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerNow {
    /// The UUID of what is loaded.
    pub identifier: Option<String>,
    /// It plays, or it starts as soon as it has read enough.
    pub is_playing: bool,
}

/// A player of finished recordings. The first player is 1. A refusal is a sentence for the person at the page.
pub trait ClipPlayer: Send + Sync {
    /// Loads it, stopped at its first sample.
    fn load(&self, player: u64, request: &PlayRequest) -> Result<(), String>;
    /// Plays from where it stands; from the start when it was at its end.
    fn play(&self, player: u64) -> Result<(), String>;
    /// Stops where it is.
    fn stop(&self, player: u64) -> Result<(), String>;
    fn now(&self, player: u64) -> Result<PlayerNow, String>;
}

/// The players of the Audio Tap at /api/recording-player. Why by the route: they run in another process.
struct RoutePlayer;

const ROUTE: &str = "/api/recording-player";

/// Reads the answer of the route.
fn answer(result: Option<wbs_plugin::RouteResult>) -> Result<Value, String> {
    match result {
        Some(Ok(Reply::Json(status, body))) => {
            let value: Value = serde_json::from_slice(&body).map_err(|error| format!("the answer of the player cannot be read: {error}"))?;
            if status == 200 { Ok(value) } else { Err(value["error"].as_str().unwrap_or("the player refuses and gives no reason").to_string()) }
        }
        Some(Err(reason)) => Err(reason),
        _ => Err("this Tap has no player for recordings".into()),
    }
}

fn send(body: &Value) -> Result<(), String> {
    answer(wbs_plugin::route_post(ROUTE, &body.to_string())).map(|_| ())
}

impl ClipPlayer for RoutePlayer {
    fn load(&self, player: u64, request: &PlayRequest) -> Result<(), String> {
        let mut body = json!({"action": "load", "player": player});
        match &request.clip {
            Some((clip, nested)) => {
                body["clip"] = clip.clone();
                body["clips"] = json!(nested);
            }
            None => body["uuid"] = json!(request.identifier),
        }
        if let Some((first, last)) = request.part {
            body["first_sample"] = json!(first);
            body["last_sample"] = json!(last);
        }
        send(&body)
    }

    fn play(&self, player: u64) -> Result<(), String> {
        send(&json!({"action": "play", "players": [player]}))
    }

    fn stop(&self, player: u64) -> Result<(), String> {
        send(&json!({"action": "stop", "players": [player]}))
    }

    fn now(&self, player: u64) -> Result<PlayerNow, String> {
        let status = answer(wbs_plugin::route_get(ROUTE, ""))?;
        let found = status["players"].as_array().into_iter().flatten().find(|row| row["player"] == player).ok_or_else(|| format!("there is no player {player}"))?;
        Ok(PlayerNow { identifier: found["uuid"].as_str().map(str::to_string), is_playing: matches!(found["state"].as_str(), Some("playing" | "cueing")) })
    }
}

static PLAYER: OnceLock<Box<dyn ClipPlayer>> = OnceLock::new();

/// Gives another player than the route of the Audio Tap, one time, before the first line is cued.
pub fn provide_player(player: Box<dyn ClipPlayer>) {
    let _ = PLAYER.set(player);
}

pub(super) fn player() -> &'static dyn ClipPlayer {
    PLAYER.get_or_init(|| Box::new(RoutePlayer)).as_ref()
}
