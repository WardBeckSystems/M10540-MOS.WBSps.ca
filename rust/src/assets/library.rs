// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the asset catalogue says of a recording, for its MOS (Media Object Server protocol) object.
//!
//! Why by its route: a plugin does not depend on another one, and the catalogue runs in another process. The answer has
//! paths and names of people too; only the four values below are read from it.

use serde_json::Value;
use wbs_plugin::reply::Reply;

/// The facts of a finished recording.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Recording {
    /// The first main title that may leave the Tap. None: nobody gave one.
    pub title: Option<String>,
    pub sample_rate: u64,
    pub sample_count: u64,
    /// The SHA-256 (Secure Hash Algorithm, 256 bits) of the audio. A recording has it from the moment that it is closed.
    pub audio_checksum: String,
}

/// Asks the catalogue for the recording with this UUID (Universally Unique Identifier).
pub(super) fn recording(identifier: &str) -> Result<Recording, String> {
    let answer = match wbs_plugin::route_get("/api/catalogue", &format!("uuid={identifier}")) {
        Some(Ok(Reply::Json(status, body))) => {
            let answer: Value = serde_json::from_slice(&body).map_err(|error| format!("the answer of the catalogue cannot be read: {error}"))?;
            if status != 200 {
                return Err(format!("the catalogue: {}", answer["error"].as_str().unwrap_or("it gives no reason")));
            }
            answer
        }
        _ => return Err("the asset catalogue, which knows the recordings, does not answer".into()),
    };
    read(&answer).map_err(|reason| format!("recording {identifier}: {reason}"))
}

/// Gives the values of `data_type` that may leave the Tap.
fn values<'answer>(answer: &'answer Value, data_type: &str) -> impl Iterator<Item = &'answer Value> {
    let entries = answer["entries"][data_type].as_array();
    entries.into_iter().flatten().filter(|entry| entry["may_leave"] == Value::Bool(true)).map(|entry| &entry["value"])
}

/// Reads the answer of the catalogue.
fn read(answer: &Value) -> Result<Recording, String> {
    let audio_checksum = answer["audio_sha256"].as_str().ok_or("it is not finished: the catalogue has no checksum of its audio")?.to_ascii_lowercase();
    if answer["files"].as_array().is_none_or(Vec::is_empty) {
        return Err("the catalogue knows no file of it".into());
    }
    let duration = values(answer, "formats").map(|format| &format["duration"]).find(|duration| duration.is_object());
    let number = |key: &str| duration.and_then(|duration| duration[key].as_u64()).filter(|number| *number > 0);
    let (Some(sample_count), Some(sample_rate)) = (number("units"), number("rate")) else {
        return Err("the catalogue does not know its length".into());
    };
    let title = values(answer, "titles")
        .filter(|title| title["kind"] == "main")
        .filter_map(|title| title["texts"][0]["text"].as_str())
        .map(str::trim)
        .find(|title| !title.is_empty())
        .map(str::to_string);
    Ok(Recording { title, sample_rate, sample_count, audio_checksum })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An answer of the catalogue, with what must not go out.
    fn answer() -> Value {
        json!({"audio_sha256": "AB", "files": [{"path": "/home/person/take.wav"}], "entries": {
            "titles": [
                {"value": {"kind": "main", "texts": [{"text": "Held back"}]}, "may_leave": false},
                {"value": {"kind": "alternative", "texts": [{"text": "Working title"}]}, "may_leave": true},
                {"value": {"kind": "main", "texts": [{"text": " Harbour "}, {"text": "Port"}]}, "may_leave": true}],
            "formats": [{"value": {"duration": {"units": 96000, "rate": 48000}}, "may_leave": true}]}})
    }

    #[test]
    fn reads_four_values_and_no_more() {
        let expected = Recording { title: Some("Harbour".into()), sample_rate: 48000, sample_count: 96000, audio_checksum: "ab".into() };
        assert_eq!(read(&answer()), Ok(expected));
    }

    #[test]
    fn refuses_what_is_not_known() {
        for (key, reason) in [("audio_sha256", "not finished"), ("files", "no file"), ("entries", "length")] {
            let mut answer = answer();
            answer[key] = Value::Null;
            assert!(read(&answer).unwrap_err().contains(reason), "{key}");
        }
        let mut untitled = answer();
        untitled["entries"]["titles"] = json!([]);
        assert_eq!(read(&untitled).unwrap().title, None);
    }
}
