// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The recordings and clips that are offered to the newsroom systems, each as one of the Tap's MOS (Media Object Server
//! protocol) objects.

use super::library::{self, Recording};
use super::{clip, cueing, identifier_of, wrong, Failure};
use crate::handle::{create_object, delete_object, tell_newsroom_peers};
use crate::xml::Element;
use crate::{event, state};
use serde_json::{json, Map, Value};

/// The most offers. Why: a page must not grow the settings file without limit.
const MOST_OFFERS: usize = 4096;
/// The most characters of an objSlug (MOS 4.0, section 6).
const MOST_SLUG: usize = 128;
/// The largest objDur and objTB (MOS 4.0, section 6).
const MOST_SAMPLES: u64 = 0xFFFF_FFFF;

/// What an object of the Tap stands for. Its objID is the UUID (Universally Unique Identifier) of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Offer {
    Recording,
    /// The record of a virtual clip, and those of the clips in it, for the player.
    Clip { clip: Value, nested: Vec<Value> },
}

impl Offer {
    fn kind(&self) -> &'static str {
        match self {
            Offer::Recording => "recording",
            Offer::Clip { .. } => "clip",
        }
    }

    /// The form in the settings file.
    pub(crate) fn to_json(&self) -> Value {
        match self {
            Offer::Recording => json!({"kind": "recording"}),
            Offer::Clip { clip, nested } => json!({"kind": "clip", "clip": clip, "clips": nested}),
        }
    }

    /// Reads the form of the settings file.
    pub(crate) fn from_json(value: &Value) -> Option<Offer> {
        match value["kind"].as_str()? {
            "recording" => Some(Offer::Recording),
            "clip" => Some(Offer::Clip { clip: value["clip"].clone(), nested: value["clips"].as_array().cloned().unwrap_or_default() }),
            _ => None,
        }
    }
}

/// Refuses a change of an object that stands for a recording or a clip. Why: its fields are those of the catalogue. A
/// newsroom system, a copy from another machine and the object form of the page must not change or delete it.
pub(crate) fn refuse_offered(object_id: &str) -> Result<(), String> {
    if state().offers.contains_key(object_id) {
        return Err(format!("object {object_id} is a recording of the Tap: only the Tap changes or withdraws it"));
    }
    Ok(())
}

/// Gives the offers as the page shows them.
pub(super) fn list() -> Vec<Value> {
    let current = state();
    let objects = current.objects.iter().filter_map(|object| {
        let identifier = object.text_of("objID");
        let offer = current.offers.get(&identifier)?;
        let number = |name: &str| object.text_of(name).parse::<u64>().ok();
        Some(json!({"uuid": identifier, "kind": offer.kind(), "title": object.text_of("objSlug"), "objDur": number("objDur"), "objTB": number("objTB"), "objRev": number("objRev"), "objAir": object.text_of("objAir")}))
    });
    objects.collect()
}

/// Makes a title fit into an objSlug: no line breaks or control characters, which XML (Extensible Markup Language) does not
/// carry, and at most MOST_SLUG characters.
fn slug_of(title: &str) -> String {
    let clean: String = title.chars().map(|character| if character.is_control() { ' ' } else { character }).collect();
    if clean.chars().count() <= MOST_SLUG {
        return clean;
    }
    clean.chars().take(MOST_SLUG - 1).chain(['…']).collect()
}

/// Reads what a request offers: the identifier, what it stands for, its title, its rate and its length.
fn read(fields: &Map<String, Value>) -> Result<(String, Offer, Recording), Failure> {
    match (fields.get("uuid").and_then(Value::as_str), fields.get("clip")) {
        (Some(text), None) => {
            let identifier = identifier_of(text).ok_or_else(|| wrong("uuid is the UUID (Universally Unique Identifier) of a recording"))?;
            let recording = library::recording(&identifier)?;
            Ok((identifier, Offer::Recording, recording))
        }
        (None, Some(record)) => {
            let nested = fields.get("clips").and_then(Value::as_array).cloned().unwrap_or_default();
            let facts = clip::facts(record, &nested, library::recording)?;
            let as_recording = Recording { title: facts.name, sample_rate: facts.sample_rate, sample_count: facts.sample_count, audio_checksum: String::new() };
            Ok((facts.identifier, Offer::Clip { clip: record.clone(), nested }, as_recording))
        }
        _ => Err(wrong("publish has the uuid of a recording, or a clip")),
    }
}

/// Makes the fields of the object.
fn object_fields(identifier: &str, facts: &Recording) -> Result<Element, String> {
    let title = facts.title.as_deref().ok_or_else(|| format!("{identifier} has no title: give a recording its main title in the catalogue, and a clip its name"))?;
    if facts.sample_count > MOST_SAMPLES || facts.sample_rate > MOST_SAMPLES {
        return Err(format!("{identifier} is longer than a MOS object can say ({MOST_SAMPLES} samples)"));
    }
    Ok(Element::new("mosObj")
        .with_text("objID", identifier)
        .with_text("objSlug", &slug_of(title))
        .with_text("objType", "AUDIO")
        .with_text("objTB", &facts.sample_rate.to_string())
        .with_text("objDur", &facts.sample_count.to_string())
        .with_text("objAir", "READY"))
}

/// Offers a finished recording or a clip, or brings its object up to date, and tells each newsroom system. When nothing
/// changed, nothing is sent.
pub(super) fn publish(fields: &Map<String, Value>) -> Result<(), Failure> {
    let (identifier, offer, facts) = read(fields)?;
    let object = object_fields(&identifier, &facts)?;
    let (known, there, count) = {
        let current = state();
        let there = current.objects.iter().find(|object| object.text_of("objID") == identifier).cloned();
        (current.offers.get(&identifier).cloned(), there, current.offers.len())
    };
    if known.is_none() && there.is_some() {
        return Err(Failure::Refused(format!("another object of the Tap has the identifier {identifier} already")));
    }
    if known.is_none() && count >= MOST_OFFERS {
        return Err(Failure::Refused(format!("{MOST_OFFERS} recordings and clips are offered already: withdraw one first")));
    }
    let is_same = there.as_ref().is_some_and(|there| ["objSlug", "objTB", "objDur"].iter().all(|name| there.text_of(name) == object.text_of(name)));
    if known.as_ref() == Some(&offer) && is_same {
        return Ok(());
    }
    // an offer whose object is gone (a settings file from elsewhere) gets a new object
    let made = create_object(&object, there.is_some().then_some(identifier.as_str()))?;
    {
        let mut current = state();
        current.offers.insert(identifier.clone(), offer);
        current.save();
    }
    // the identifier alone: a title does not belong in the log
    event(format!("{identifier} offered to the newsroom systems"));
    tell_newsroom_peers(made);
    Ok(())
}

/// Takes an offer back and tells each newsroom system (DELETED). The recording is not touched.
pub(super) fn withdraw(fields: &Map<String, Value>) -> Result<(), Failure> {
    let identifier = fields.get("uuid").and_then(Value::as_str).and_then(identifier_of).ok_or_else(|| wrong("uuid is that of an offered recording or clip"))?;
    if !state().offers.contains_key(&identifier) {
        return Err(Failure::Refused(format!("{identifier} is not offered")));
    }
    if cueing::is_cued(&identifier) {
        return Err(Failure::Refused(format!("a line of a rundown has {identifier} cued: stop it first")));
    }
    let object = delete_object(&identifier);
    {
        let mut current = state();
        current.offers.remove(&identifier);
        current.save();
    }
    event(format!("{identifier} withdrawn from the newsroom systems"));
    if let Ok(object) = object {
        tell_newsroom_peers(object);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(title: Option<&str>, sample_count: u64) -> Recording {
        Recording { title: title.map(str::to_string), sample_rate: 48000, sample_count, audio_checksum: "ab".into() }
    }

    #[test]
    fn the_object_has_what_mos_can_carry() {
        let object = object_fields("one", &facts(Some("Line\u{1}one\nand two"), 96000)).unwrap();
        assert_eq!(object.text_of("objSlug"), "Line one and two");
        assert_eq!((object.text_of("objTB"), object.text_of("objDur")), ("48000".into(), "96000".into()));
        let long = object_fields("one", &facts(Some(&"é".repeat(200)), 1)).unwrap().text_of("objSlug");
        assert_eq!((long.chars().count(), long.ends_with('…')), (MOST_SLUG, true));
        assert!(object_fields("one", &facts(None, 1)).unwrap_err().contains("no title"));
        assert!(object_fields("one", &facts(Some("Long"), MOST_SAMPLES + 1)).unwrap_err().contains("longer"));
    }

    #[test]
    fn an_offer_is_the_same_after_the_file() {
        for offer in [Offer::Recording, Offer::Clip { clip: json!({"uuid": "one"}), nested: vec![json!({"uuid": "two"})] }] {
            assert_eq!(Offer::from_json(&offer.to_json()), Some(offer));
        }
        assert_eq!(Offer::from_json(&json!({"kind": "picture"})), None);
    }
}
