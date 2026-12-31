// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The objects of the Tap as a MOS (Media Object Server protocol) device: what answers the object messages of an NCS
//! (Newsroom Computer System), and the store itself (made, changed, deleted, searched and told to each NCS).

use super::{DeviceRequest, Reply};
use crate::assets::refuse_offered;
use crate::handle::{answer, object_acknowledge, send_to};
use crate::message::now_text;
use crate::received::{held_bytes, MOST_BYTES_OF_A_DEVICE, MOST_OBJECTS_OF_A_DEVICE};
use crate::xml::Element;
use crate::{event, state, Role};
use std::collections::BTreeSet;
use std::sync::Mutex;

/// The longest pause between two objects that mosReqAll can ask for, in seconds.
const LONGEST_PAUSE: u64 = 60;

/// The peers that all objects are sent to now.
static SENDING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Holds a peer in SENDING until its objects are sent.
struct Sending(String);

impl Sending {
    /// Takes the place of `peer`. None: the objects are on their way to it already.
    fn begin(peer: &str) -> Option<Sending> {
        crate::lock(&SENDING).insert(peer.to_string()).then(|| Sending(peer.to_string()))
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        crate::lock(&SENDING).remove(&self.0);
    }
}

/// mosReqObj: the object, or a NACK.
pub(super) fn send_one(request: &DeviceRequest) -> Reply {
    let object_id = request.body().text_of("objID");
    let found = state()
        .objects
        .iter()
        .find(|object| object.text_of("objID") == object_id)
        .cloned();
    match found {
        Some(object) => (vec![answer(request.message, object)], "object sent".into()),
        None => (
            vec![answer(
                request.message,
                object_acknowledge(&object_id, "0", false, "unknown object"),
            )],
            "unknown object".into(),
        ),
    }
}

/// mosReqAll: a mosAck now, and the objects after it. One at a time for each peer.
///
/// Why: each request had its own thread and its own copy of all objects, and a long pause kept them for days.
pub(super) fn send_all(request: &DeviceRequest) -> Reply {
    let pause: u64 = request.body().text_of("pause").parse().unwrap_or(0).min(LONGEST_PAUSE);
    let Some(sending) = Sending::begin(request.peer) else {
        let why = "the objects are on their way already";
        return (vec![answer(request.message, object_acknowledge("", "", false, why))], why.into());
    };
    let objects = state().objects.clone();
    let peer = request.peer.to_string();
    // mosAck first; then mosListAll (pause 0), or each mosObj with the pause between
    std::thread::spawn(move || {
        let _sending = sending;
        std::thread::sleep(std::time::Duration::from_millis(200));
        if pause == 0 {
            let mut list = Element::new("mosListAll");
            for object in objects {
                list.push(object);
            }
            let _ = send_to(&peer, list);
        } else {
            for object in objects {
                if send_to(&peer, object).is_err() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(pause));
            }
        }
    });
    (
        vec![answer(
            request.message,
            object_acknowledge("", "", true, ""),
        )],
        format!("all objects to follow (pause {pause})"),
    )
}

/// mosObjCreate: makes the object, and sends it after the mosAck.
pub(super) fn create_requested(request: &DeviceRequest) -> Reply {
    match create_object(request.body(), None) {
        Ok(object) => {
            let object_id = object.text_of("objID");
            let peer = request.peer.to_string();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let _ = send_to(&peer, object);
            });
            (
                vec![answer(
                    request.message,
                    object_acknowledge(&object_id, "1", true, &object_id),
                )],
                format!("object {object_id} made"),
            )
        }
        Err(why) => (
            vec![answer(
                request.message,
                object_acknowledge("", "", false, &why),
            )],
            why,
        ),
    }
}

/// mosReqObjAction: NEW, UPDATE or DELETE of one object.
pub(super) fn act_on_one(request: &DeviceRequest) -> Reply {
    let body = request.body();
    let operation = body
        .attribute("operation")
        .unwrap_or("")
        .to_ascii_uppercase();
    let object_id = body.attribute("objID").unwrap_or("").to_string();
    let result = match operation.as_str() {
        "NEW" => create_object(body, None),
        "UPDATE" => refuse_offered(&object_id).and_then(|()| create_object(body, Some(&object_id))),
        "DELETE" => refuse_offered(&object_id).and_then(|()| delete_object(&object_id)),
        _ => Err(format!("unknown operation {operation}")),
    };
    match result {
        Ok(object) => {
            let (object_id, revision) = (object.text_of("objID"), object.text_of("objRev"));
            tell_newsroom_peers(object);
            (
                vec![answer(
                    request.message,
                    object_acknowledge(&object_id, &revision, true, &object_id),
                )],
                format!("{operation} {object_id}"),
            )
        }
        Err(why) => (
            vec![answer(
                request.message,
                object_acknowledge(&object_id, "", false, &why),
            )],
            why,
        ),
    }
}

/// mosReqObjList: the search of profile 3.
pub(super) fn list_found(request: &DeviceRequest) -> Reply {
    let list = search(request.body());
    let total = list.text_of("listReturnTotal");
    (
        vec![answer(request.message, list)],
        format!("{total} found"),
    )
}

/// mosReqSearchableSchema: there is no schema of its own.
pub(super) fn searchable_schema(request: &DeviceRequest) -> Reply {
    let mut schema = Element::new("mosListSearchableSchema").with_text("mosSchema", "");
    if let Some(user) = request.body().attribute("username") {
        schema = schema.with_attribute("username", user);
    }
    (
        vec![answer(request.message, schema)],
        "no schema: the general search only".into(),
    )
}

/// The fields of a mosObj in the specification's order, each with its default when it is left out.
const OBJECT_FIELDS: [(&str, &str); 16] = [
    ("objID", ""),
    ("objSlug", ""),
    ("mosAbstract", ""),
    ("objGroup", ""),
    ("objType", "OTHER"),
    ("objTB", "48000"),
    ("objRev", "1"),
    ("objDur", "0"),
    ("status", "NEW"),
    ("objAir", "READY"),
    ("objPaths", ""),
    ("createdBy", ""),
    ("created", ""),
    ("changedBy", ""),
    ("changed", ""),
    ("description", ""),
];

/// Refuses `object` when the Tap's objects would then be too many or too large. `existing` is the place of its former copy.
///
/// Why: a peer can ask the Tap to make objects without end, and each is kept and saved.
fn check_room(objects: &[Element], object: &Element, existing: Option<usize>) -> Result<(), String> {
    let former = existing.map_or(0, |index| held_bytes(&objects[index]));
    let bytes = objects.iter().map(held_bytes).sum::<usize>() - former + held_bytes(object);
    if existing.is_none() && objects.len() >= MOST_OBJECTS_OF_A_DEVICE || held_bytes(object) > former && bytes > MOST_BYTES_OF_A_DEVICE {
        return Err("no room for more objects".into());
    }
    Ok(())
}

/// Makes (or, with `update`, changes) one of the Tap's objects from the fields given, and keeps it.
pub fn create_object(fields: &Element, update: Option<&str>) -> Result<Element, String> {
    let mut current = state();
    let user = current.settings.mos_id.clone();
    let existing = match update {
        Some(object_id) => Some(
            current
                .objects
                .iter()
                .position(|object| object.text_of("objID") == object_id)
                .ok_or_else(|| format!("no object {object_id}"))?,
        ),
        None => None,
    };
    let before = existing.map(|index| current.objects[index].clone());
    let object_id = match (&before, fields.optional_text("objID")) {
        (Some(object), _) => object.text_of("objID"),
        (None, Some(given)) => {
            if current
                .objects
                .iter()
                .any(|object| object.text_of("objID") == given)
            {
                return Err(format!("object {given} is there already"));
            }
            given
        }
        (None, None) => format!("WBS{:08}", current.message_id()),
    };
    if fields.optional_text("objSlug").is_none() && before.is_none() {
        return Err("objSlug is needed".into());
    }
    let now = now_text();
    let mut object = Element::new("mosObj");
    for (name, default) in OBJECT_FIELDS {
        let given = fields
            .child(name)
            .filter(|field| !field.children.is_empty())
            .cloned();
        let kept = before
            .as_ref()
            .and_then(|object| object.child(name).cloned());
        let value = match name {
            "objID" => Some(Element::text_element(name, &object_id)),
            "objRev" => Some(Element::text_element(
                name,
                &before
                    .as_ref()
                    .map(|object| object.text_of("objRev").parse::<u64>().unwrap_or(0) + 1)
                    .unwrap_or(1)
                    .to_string(),
            )),
            "status" => Some(Element::text_element(
                name,
                if before.is_some() { "UPDATED" } else { "NEW" },
            )),
            "created" => kept.or_else(|| Some(Element::text_element(name, &now))),
            "createdBy" => kept
                .or(given)
                .or_else(|| Some(Element::text_element(name, &user))),
            "changed" => Some(Element::text_element(name, &now)),
            "changedBy" => given.or_else(|| Some(Element::text_element(name, &user))),
            _ => given.or(kept).or_else(|| {
                (!default.is_empty() || matches!(name, "description"))
                    .then(|| Element::text_element(name, default))
            }),
        };
        if let Some(value) = value {
            object.push(value);
        }
    }
    let metadata: Vec<Element> = fields
        .children_named("mosExternalMetadata")
        .cloned()
        .collect();
    let metadata = if metadata.is_empty() {
        before
            .as_ref()
            .map(|object| {
                object
                    .children_named("mosExternalMetadata")
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    } else {
        metadata
    };
    for item in metadata {
        object.push(item);
    }
    check_room(&current.objects, &object, existing)?;
    match existing {
        Some(index) => current.objects[index] = object.clone(),
        None => current.objects.push(object.clone()),
    }
    current.save();
    Ok(object)
}

/// Deletes one of the Tap's objects, and gives it as it goes (status DELETED).
pub(crate) fn delete_object(object_id: &str) -> Result<Element, String> {
    let mut current = state();
    let index = current
        .objects
        .iter()
        .position(|object| object.text_of("objID") == object_id)
        .ok_or_else(|| format!("no object {object_id}"))?;
    let mut object = current.objects.remove(index);
    current.save();
    object.set_text("status", "DELETED");
    object.set_text("changed", &now_text());
    Ok(object)
}

/// Sends an object to each NCS the Tap knows (profile 1: a MOS device tells its NCSs of every change).
pub(crate) fn tell_newsroom_peers(object: Element) {
    let peers: Vec<String> = state()
        .settings
        .peers
        .iter()
        .filter(|peer| peer.role == Role::Ncs)
        .map(|peer| peer.name.clone())
        .collect();
    for peer in peers {
        if let Err(why) = send_to(&peer, object.clone()) {
            event(format!("object to {peer}: {why}"));
        }
    }
}

/// The search of profile 3 (mosReqObjList): the general search's words, and each searchField of the form
/// /mosObj/<field>[contains(…,'value')] or […='value'], all in the object; then the part from listReturnStart to
/// listReturnEnd.
pub fn search(request: &Element) -> Element {
    let words: Vec<String> = request
        .text_of("generalSearch")
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let fields: Vec<(String, String)> = request
        .children_named("searchGroup")
        .flat_map(|group| group.children_named("searchField"))
        .filter_map(|field| {
            let path = field.attribute("XPath")?;
            let name = path
                .trim_start_matches("/mosObj/")
                .split(['[', '/'])
                .next()?
                .to_string();
            let value = path.split('\'').nth(1).unwrap_or("").to_lowercase();
            Some((name, value))
        })
        .collect();
    let current = state();
    let matching: Vec<Element> = current
        .objects
        .iter()
        .filter(|object| {
            let all = object.text().to_lowercase() + " " + &object.to_xml().to_lowercase();
            words.iter().all(|word| all.contains(word))
                && fields.iter().all(|(name, value)| {
                    object.text_of(name).to_lowercase().contains(value.as_str())
                })
        })
        .cloned()
        .collect();
    drop(current);
    let start: usize = request
        .text_of("listReturnStart")
        .parse()
        .unwrap_or(1)
        .max(1);
    let end: usize = request
        .text_of("listReturnEnd")
        .parse()
        .ok()
        .filter(|end: &usize| *end >= start)
        .unwrap_or(start + 49);
    let part: Vec<Element> = matching
        .iter()
        .skip(start - 1)
        .take(end + 1 - start)
        .cloned()
        .collect();
    let mut list = Element::new("mosObjList")
        .with_text("queryID", &request.text_of("queryID"))
        .with_text("listReturnStart", &start.to_string())
        .with_text(
            "listReturnEnd",
            &(start + part.len().saturating_sub(1)).to_string(),
        )
        .with_text("listReturnTotal", &matching.len().to_string());
    if part.is_empty() {
        list = list.with_text("listReturnStatus", "no objects found");
    } else {
        let mut holder = Element::new("list");
        for object in part {
            holder.push(object);
        }
        list = list.with(holder);
    }
    if let Some(user) = request.attribute("username") {
        list = list.with_attribute("username", user);
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_objects_of_the_tap_have_a_limit() {
        let object = |length: usize| Element::new("mosObj").with_text("description", &"x".repeat(length));
        let many = vec![object(1); MOST_OBJECTS_OF_A_DEVICE];
        assert!(check_room(&many[1..], &object(1), None).is_ok());
        assert!(check_room(&many, &object(1), None).is_err());
        assert!(check_room(&many, &object(2), Some(0)).is_ok(), "one that is kept can change");
        let large = vec![object(MOST_BYTES_OF_A_DEVICE / 2); 2];
        assert!(check_room(&large, &object(1), None).is_err());
        assert!(check_room(&large, &object(1), Some(0)).is_ok(), "it can become smaller");
    }
}
