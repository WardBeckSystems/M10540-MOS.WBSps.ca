// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Reads as much of the record of a virtual clip (WardBeckSystems/WBSps.ca-Site-building-tools#160) as its MOS (Media
//! Object Server protocol) object needs: its identifier, name, rate and length, and the recordings that it points at.
//!
//! Why not with the crate wbs-virtual-clips: that is in the Audio Tap, and this repository builds alone. The player reads the
//! whole record with that crate, and checks it again, when the line is loaded. A test in the Audio Tap compares the lengths.

use super::identifier_of;
use super::library::Recording;
use serde_json::Value;
use std::collections::BTreeMap;

/// The one version of the record that is read here. A newer one can mean something else, so it is refused.
const SCHEMA: &str = "wbs-virtual-clip/1";
/// The longest records of one clip with those in it, in bytes. Why: they are kept in the settings file of MOS.
const MOST_BYTES: usize = 256 * 1024;

/// What is known of a clip from its record alone.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ClipFacts {
    pub identifier: String,
    pub name: Option<String>,
    pub sample_rate: u64,
    pub sample_count: u64,
}

/// One pointer of a clip.
struct Pointer {
    is_clip: bool,
    identifier: String,
    last_sample: u64,
    sample_rate: u64,
    audio_checksum: Option<String>,
}

fn number(value: &Value, what: &str) -> Result<u64, String> {
    value.as_u64().ok_or_else(|| format!("{what} is a whole number"))
}

/// Gives the samples of a fade or a gap that may be absent.
fn number_or_none(value: &Value, what: &str) -> Result<u64, String> {
    if value.is_null() { Ok(0) } else { number(value, what) }
}

/// Reads the source of a piece.
fn pointer(piece: &Value, last_sample: u64) -> Result<Pointer, String> {
    let source = &piece["source"];
    let is_clip = match source["kind"].as_str() {
        Some("asset") => false,
        Some("clip") => true,
        _ => return Err("the source of a piece is an asset or a clip".into()),
    };
    Ok(Pointer {
        is_clip,
        identifier: source["uuid"].as_str().and_then(identifier_of).ok_or("the source of a piece has no UUID (Universally Unique Identifier)")?,
        last_sample,
        sample_rate: number(&source["sample_rate"], "the rate of a source")?,
        audio_checksum: source["audio_sha256"].as_str().map(str::to_ascii_lowercase),
    })
}

/// Reads one record: its facts, and what it points at.
fn read(record: &Value) -> Result<(ClipFacts, Vec<Pointer>), String> {
    if record["schema"] != SCHEMA {
        return Err(format!("the schema of a clip is {SCHEMA}"));
    }
    let identifier = record["uuid"].as_str().and_then(identifier_of).ok_or("a clip has a UUID (Universally Unique Identifier)")?;
    let sample_rate = number(&record["sample_rate"], "the rate of a clip").and_then(|rate| if rate > 0 { Ok(rate) } else { Err("the rate of a clip is 0".into()) })?;
    let pieces = record["pieces"].as_array().filter(|pieces| !pieces.is_empty()).ok_or("a clip has one piece or more")?;
    let (mut pointers, mut end) = (Vec::with_capacity(pieces.len()), 0u64);
    for piece in pieces {
        let (first, last) = (number(&piece["first_sample"], "first_sample")?, number(&piece["last_sample"], "last_sample")?);
        let length = last.checked_sub(first).and_then(|length| length.checked_add(1)).ok_or("first_sample is after last_sample")?;
        let gap = number_or_none(&piece["gap_before_samples"], "gap_before_samples")?;
        let crossfade = number_or_none(&piece["crossfade_before"]["samples"], "the length of a crossfade")?;
        // the crossfade is a part of both pieces, so that much is counted one time
        let start = end.checked_add(gap).and_then(|start| start.checked_sub(crossfade)).ok_or("a crossfade is longer than what is before it")?;
        end = start.checked_add(length).ok_or("the clip is too long")?;
        pointers.push(pointer(piece, last)?);
    }
    let name = record["name"].as_str().map(str::trim).filter(|name| !name.is_empty()).map(str::to_string);
    Ok((ClipFacts { identifier, name, sample_rate, sample_count: end }, pointers))
}

/// Checks that a pointer is inside what it points at.
fn check(pointer: &Pointer, sample_rate: u64, sample_count: u64) -> Result<(), String> {
    if pointer.sample_rate != sample_rate {
        return Err(format!("the clip counts at another sample rate than {}", pointer.identifier));
    }
    if pointer.last_sample >= sample_count {
        return Err(format!("the clip goes on after the end of {}", pointer.identifier));
    }
    Ok(())
}

/// Reads `record` and the clips that are in it (`nested`), and asks `recording` for each recording that they use. Each one
/// must be finished, and the same as when the clip was made.
pub(super) fn facts(record: &Value, nested: &[Value], recording: impl Fn(&str) -> Result<Recording, String>) -> Result<ClipFacts, String> {
    if record.to_string().len() + nested.iter().map(|record| record.to_string().len()).sum::<usize>() > MOST_BYTES {
        return Err(format!("the records of the clip are longer than {MOST_BYTES} bytes"));
    }
    let (clip, mut pointers) = read(record)?;
    let mut clips = BTreeMap::new();
    for record in nested {
        let (facts, more) = read(record)?;
        pointers.extend(more);
        clips.insert(facts.identifier.clone(), facts);
    }
    let mut recordings: BTreeMap<String, Recording> = BTreeMap::new();
    for pointer in &pointers {
        if pointer.is_clip {
            let inner = clips.get(&pointer.identifier).ok_or_else(|| format!("clip {} is used, and its record is not in clips", pointer.identifier))?;
            check(pointer, inner.sample_rate, inner.sample_count)?;
            continue;
        }
        if !recordings.contains_key(&pointer.identifier) {
            recordings.insert(pointer.identifier.clone(), recording(&pointer.identifier)?);
        }
        let known = &recordings[&pointer.identifier];
        check(pointer, known.sample_rate, known.sample_count)?;
        if pointer.audio_checksum.as_ref().is_some_and(|checksum| *checksum != known.audio_checksum) {
            return Err(format!("recording {} has other audio than when the clip was made", pointer.identifier));
        }
    }
    Ok(clip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLIP: &str = "019b7212-0000-7000-8000-0000000000c1";
    const INNER: &str = "019b7212-0000-7000-8000-0000000000c2";
    const TAKE: &str = "019b7212-0000-7000-8000-00000000000a";

    fn piece(kind: &str, identifier: &str, first: u64, last: u64) -> Value {
        json!({"source": {"kind": kind, "uuid": identifier, "sample_rate": 48000}, "first_sample": first, "last_sample": last, "tracks": [1]})
    }

    fn clip(identifier: &str, pieces: Vec<Value>) -> Value {
        json!({"schema": SCHEMA, "uuid": identifier, "name": "A clip", "sample_rate": 48000, "pieces": pieces})
    }

    fn take(_: &str) -> Result<Recording, String> {
        Ok(Recording { title: None, sample_rate: 48000, sample_count: 1000, audio_checksum: "ab".into() })
    }

    #[test]
    fn a_gap_makes_it_longer_and_a_crossfade_shorter() {
        let mut second = piece("asset", TAKE, 0, 99);
        second["gap_before_samples"] = json!(50);
        let mut third = piece("asset", TAKE, 900, 999);
        third["crossfade_before"] = json!({"samples": 10, "shape": "linear"});
        let facts = facts(&clip(CLIP, vec![piece("asset", TAKE, 100, 199), second, third]), &[], take).unwrap();
        assert_eq!((facts.sample_count, facts.name.as_deref()), (100 + 50 + 100 - 10 + 100, Some("A clip")));
    }

    #[test]
    fn a_clip_in_a_clip_needs_its_record() {
        let outer = clip(CLIP, vec![piece("clip", INNER, 0, 9)]);
        assert!(facts(&outer, &[], take).unwrap_err().contains("not in clips"));
        assert_eq!(facts(&outer, &[clip(INNER, vec![piece("asset", TAKE, 0, 9)])], take).unwrap().sample_count, 10);
        assert!(facts(&outer, &[clip(INNER, vec![piece("asset", TAKE, 0, 8)])], take).unwrap_err().contains("after the end"));
    }

    #[test]
    fn refuses_what_does_not_fit() {
        let refused = |change: &dyn Fn(&mut Value)| {
            let mut record = clip(CLIP, vec![piece("asset", TAKE, 0, 99)]);
            change(&mut record);
            facts(&record, &[], take).unwrap_err()
        };
        assert!(refused(&|record| record["schema"] = json!("wbs-virtual-clip/2")).contains("schema"));
        assert!(refused(&|record| record["pieces"][0]["last_sample"] = json!(1000)).contains("after the end"));
        assert!(refused(&|record| record["pieces"][0]["first_sample"] = json!(100)).contains("first_sample"));
        assert!(refused(&|record| record["pieces"][0]["source"]["sample_rate"] = json!(44100)).contains("rate"));
        assert!(refused(&|record| record["pieces"][0]["source"]["audio_sha256"] = json!("cd")).contains("other audio"));
        assert!(refused(&|record| record["pieces"][0]["crossfade_before"] = json!({"samples": 1})).contains("crossfade"));
        assert!(refused(&|record| record["pieces"] = json!([])).contains("one piece"));
        assert!(refused(&|record| record["note"] = json!("n".repeat(MOST_BYTES))).contains("longer"));
        assert!(facts(&clip(CLIP, vec![piece("asset", TAKE, 0, 9)]), &[], |_| Err("not finished".into())).unwrap_err().contains("not finished"));
    }
}
