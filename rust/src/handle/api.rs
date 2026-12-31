// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the API (Application Programming Interface) asks of MOS (Media Object Server protocol): the requests, the
//! running orders, the controls, the statuses and the objects that the Tap makes from the fields of a POST.

use super::newsroom::change_own_order;
use super::{create_object, delete_object, send_to, tell_newsroom_peers};
use crate::assets::refuse_offered;
use crate::message::{now_text, port_of, Message, Port};
use crate::running::RunningOrder;
use crate::xml::{self, Element};
use crate::{event, link, state, Role};
use serde_json::{json, Value};

/// POST {"send": {peer, xml}}: a body (wrapped and numbered here) or a whole <mos> message (sent as it is).
pub fn send_raw(peer: &str, text: &str) -> Result<i64, String> {
    let element = xml::parse(text)?;
    if element.name == "mos" {
        let message = Message::parse(text)?;
        let message_id = message.message_id.unwrap_or(0);
        link::send(peer, message)?;
        return Ok(message_id);
    }
    send_to(peer, element)
}

/// The text of a JSON field, trimmed.
fn field(value: &Value, key: &str) -> String {
    match &value[key] {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

/// POST {"request": {peer, kind, …}}: one of the Tap's requests, built from its fields.
pub fn request(ask: &Value) -> Result<i64, String> {
    let peer = field(ask, "peer");
    let kind = field(ask, "kind");
    let body = match kind.as_str() {
        "heartbeat" => Element::new("heartbeat").with_text("time", &now_text()),
        "keepAlive" => Element::new("keepAlive"),
        "reqMachInfo" => Element::new("reqMachInfo"),
        "mosReqAll" => Element::new("mosReqAll").with_text("pause", &Some(field(ask, "pause")).filter(|pause| !pause.is_empty()).unwrap_or_else(|| "0".into())),
        "mosReqObj" => Element::new("mosReqObj").with_text("objID", &field(ask, "objID")),
        "roReq" => Element::new("roReq").with_text("roID", &field(ask, "roID")),
        "roReqAll" => Element::new("roReqAll"),
        "mosReqSearchableSchema" => Element::new("mosReqSearchableSchema").with_attribute("username", &field(ask, "username")),
        "mosReqObjList" => {
            let mut list = Element::new("mosReqObjList")
                .with_text("queryID", &Some(field(ask, "queryID")).filter(|text| !text.is_empty()).unwrap_or_else(|| format!("{:.0}", wbs_common::now_seconds() * 1000.0)))
                .with_text("listReturnStart", &Some(field(ask, "start")).filter(|text| !text.is_empty()).unwrap_or_else(|| "1".into()))
                .with_text("listReturnEnd", &Some(field(ask, "end")).filter(|text| !text.is_empty()).unwrap_or_else(|| "50".into()))
                .with_text("generalSearch", &field(ask, "search"))
                .with_text("mosSchema", &field(ask, "schema"));
            let user = field(ask, "username");
            if !user.is_empty() {
                list = list.with_attribute("username", &user);
            }
            list
        }
        "mosObjCreate" => Element::new("mosObjCreate")
            .with_text("objSlug", &field(ask, "slug"))
            .with_optional("objGroup", Some(field(ask, "group").as_str()))
            .with_text("objType", &Some(field(ask, "type")).filter(|text| !text.is_empty()).unwrap_or_else(|| "OTHER".into()))
            .with_text("objTB", &Some(field(ask, "tb")).filter(|text| !text.is_empty()).unwrap_or_else(|| "48000".into()))
            .with_optional("objDur", Some(field(ask, "dur").as_str()))
            .with_optional("description", Some(field(ask, "description").as_str())),
        "mosReqObjAction" => {
            let mut action = Element::new("mosReqObjAction").with_attribute("operation", &field(ask, "operation").to_ascii_uppercase());
            let object_id = field(ask, "objID");
            if !object_id.is_empty() {
                action = action.with_attribute("objID", &object_id);
            }
            action
                .with_optional("objSlug", Some(field(ask, "slug").as_str()))
                .with_optional("objType", Some(field(ask, "type").as_str()))
                .with_optional("objTB", Some(field(ask, "tb").as_str()))
                .with_optional("objDur", Some(field(ask, "dur").as_str()))
                .with_optional("description", Some(field(ask, "description").as_str()))
        }
        "roReadyToAir" => Element::new("roReadyToAir").with_text("roID", &field(ask, "roID")).with_text("roAir", &Some(field(ask, "air")).filter(|text| !text.is_empty()).unwrap_or_else(|| "READY".into())),
        "" => return Err("request.kind: heartbeat, reqMachInfo, mosReqAll, mosReqObj, roReq, roReqAll, mosReqObjList, mosReqSearchableSchema, mosObjCreate, mosReqObjAction, roReadyToAir, keepAlive".into()),
        other => return Err(format!("request.kind {other}: not a request the Tap builds (send it whole with \"send\")")),
    };
    send_to(&peer, body)
}

/// POST {"order": …}: makes or changes one of the Tap's own running orders.
/// - {"xml": "<roCreate>…"} or "<roReplace>…": the whole order.
/// - {"xml": "<roElementAction …>"}, "<roMetadataReplace>", "<roDelete>" or a single-purpose story or item message:
///   a change to an order the Tap has; it goes on to each device the order was sent to.
/// - {roID, slug, channel, stories: [{storyID, slug, number, items: [{itemID, objID, mosID, slug, channel, duration}]}]}.
///
/// With "peer", the order (or the change) is sent to that MOS device too.
pub fn make_order(value: &Value) -> Result<Value, String> {
    let body = match value["xml"].as_str() {
        Some(text) => xml::parse(text)?,
        None => order_from_json(value)?,
    };
    let running_order_id = body.text_of("roID");
    let kind = body.name.clone();
    match kind.as_str() {
        "roCreate" | "roReplace" => {
            let order = RunningOrder::from_message(&body)?;
            let mut current = state();
            order.check_room(current.room_of_own_order(&running_order_id))?;
            if !current.newsroom_orders.contains_key(&running_order_id) && current.newsroom_orders.len() >= super::MOST_ORDERS {
                return Err(format!("{} running orders are kept already: delete one first", super::MOST_ORDERS));
            }
            let existed = current
                .newsroom_orders
                .insert(running_order_id.clone(), order)
                .is_some();
            current.save();
            let peers = current
                .sent_to
                .get(&running_order_id)
                .cloned()
                .unwrap_or_default();
            drop(current);
            // the devices that have it get it again whole
            for peer in peers.iter().filter(|_| existed) {
                if let Err(why) = send_to(peer, body_named(&body, "roReplace")) {
                    event(format!("{running_order_id} to {peer}: {why}"));
                }
            }
            event(format!(
                "running order {running_order_id} {}",
                if existed { "replaced" } else { "made" }
            ));
        }
        "roDelete" => {
            let mut current = state();
            current
                .newsroom_orders
                .remove(&running_order_id)
                .ok_or_else(|| format!("no running order {running_order_id}"))?;
            current.save();
            let peers = current
                .sent_to
                .remove(&running_order_id)
                .unwrap_or_default();
            drop(current);
            for peer in peers {
                let _ = send_to(&peer, body.clone());
            }
            event(format!("running order {running_order_id} deleted"));
            return Ok(json!({"deleted": running_order_id}));
        }
        "roMetadataReplace" => change_own_order(
            &running_order_id,
            |order| {
                order.replace_metadata(&body);
                Ok(())
            },
            || body.clone(),
        )?,
        "roElementAction" => change_own_order(
            &running_order_id,
            |order| order.element_action(&body),
            || body.clone(),
        )?,
        _ if kind.starts_with("roStory") || kind.starts_with("roItem") => change_own_order(
            &running_order_id,
            |order| order.legacy_action(&body),
            || body.clone(),
        )?,
        other => {
            return Err(format!(
                "order: <{other}> is not a running order or a change of one"
            ))
        }
    }
    if let Some(peer) = value["peer"].as_str().filter(|peer| !peer.is_empty()) {
        if matches!(kind.as_str(), "roCreate" | "roReplace") {
            return send_order(&json!({"roID": running_order_id, "peer": peer, "kind": "create"}));
        }
    }
    Ok(state()
        .newsroom_orders
        .get(&running_order_id)
        .map(RunningOrder::to_json)
        .unwrap_or(Value::Null))
}

/// A copy of a body under another name.
fn body_named(body: &Element, name: &str) -> Element {
    let mut renamed = body.clone();
    renamed.name = name.into();
    renamed
}

/// Builds roCreate from the face's JSON (JavaScript Object Notation).
fn order_from_json(value: &Value) -> Result<Element, String> {
    let running_order_id = field(value, "roID");
    if running_order_id.is_empty() {
        return Err("order: roID (or xml) is needed".into());
    }
    let mut body = Element::new("roCreate")
        .with_text("roID", &running_order_id)
        .with_text("roSlug", &field(value, "slug"))
        .with_optional("roChannel", Some(field(value, "channel").as_str()))
        .with_optional("roEdStart", Some(field(value, "start").as_str()))
        .with_optional("roEdDur", Some(field(value, "duration").as_str()));
    for story in value["stories"].as_array().into_iter().flatten() {
        let mut story_element = Element::new("story")
            .with_text("storyID", &field(story, "storyID"))
            .with_optional("storySlug", Some(field(story, "slug").as_str()))
            .with_optional("storyNum", Some(field(story, "number").as_str()));
        for item in story["items"].as_array().into_iter().flatten() {
            story_element.push(
                Element::new("item")
                    .with_text("itemID", &field(item, "itemID"))
                    .with_optional("itemSlug", Some(field(item, "slug").as_str()))
                    .with_text("objID", &field(item, "objID"))
                    .with_text("mosID", &field(item, "mosID"))
                    .with_optional("itemChannel", Some(field(item, "channel").as_str()))
                    .with_optional("itemEdDur", Some(field(item, "duration").as_str())),
            );
        }
        body.push(story_element);
    }
    Ok(body)
}

/// POST {"order_send": {roID, peer, kind}}: kind "create" (roCreate, the default), "replace", "delete", "ready"
/// (roReadyToAir READY), "not ready", "metadata" (roMetadataReplace) or "list" (roList).
pub fn send_order(value: &Value) -> Result<Value, String> {
    let running_order_id = field(value, "roID");
    let peer = field(value, "peer");
    let kind = Some(field(value, "kind"))
        .filter(|kind| !kind.is_empty())
        .unwrap_or_else(|| "create".into());
    let order = state()
        .newsroom_orders
        .get(&running_order_id)
        .cloned()
        .ok_or_else(|| format!("no running order {running_order_id}"))?;
    let body = match kind.as_str() {
        "create" => order.to_message("roCreate"),
        "replace" => order.to_message("roReplace"),
        "list" => order.to_message("roList"),
        "metadata" => body_named(&order.summary(), "roMetadataReplace"),
        "delete" => Element::new("roDelete").with_text("roID", &running_order_id),
        "ready" => Element::new("roReadyToAir")
            .with_text("roID", &running_order_id)
            .with_text("roAir", "READY"),
        "not ready" => Element::new("roReadyToAir")
            .with_text("roID", &running_order_id)
            .with_text("roAir", "NOT READY"),
        other => {
            return Err(format!(
            "order_send.kind {other}: create, replace, delete, ready, not ready, metadata or list"
        ))
        }
    };
    let message_id = send_to(&peer, body)?;
    let mut current = state();
    let peers = current.sent_to.entry(running_order_id.clone()).or_default();
    if kind == "delete" {
        peers.retain(|name| name != &peer);
    } else if !peers.contains(&peer) {
        peers.push(peer.clone());
    }
    current.save();
    Ok(json!({"sent": message_id, "roID": running_order_id, "peer": peer}))
}

/// POST {"control": {peer, roID, storyID, itemID, command}}: roCtrl (READY, EXECUTE, PAUSE, STOP, SIGNAL) at the
/// level the IDs give; command "CUE" sends roItemCue instead (with roEventType and roEventTime).
pub fn send_control(value: &Value) -> Result<Value, String> {
    let peer = field(value, "peer");
    let command = field(value, "command").to_ascii_uppercase();
    let (running_order_id, story_id, item_id) = (
        field(value, "roID"),
        field(value, "storyID"),
        field(value, "itemID"),
    );
    let body = if command == "CUE" {
        let mos_id = state()
            .peer(&peer)
            .map(|peer| peer.id.clone())
            .unwrap_or_default();
        Element::new("roItemCue")
            .with_text("mosID", &mos_id)
            .with_text("roID", &running_order_id)
            .with_text("storyID", &story_id)
            .with_text("itemID", &item_id)
            .with_text(
                "roEventType",
                &Some(field(value, "event"))
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| "CUE".into()),
            )
            .with_text(
                "roEventTime",
                &Some(field(value, "time"))
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(now_text),
            )
    } else if matches!(
        command.as_str(),
        "READY" | "EXECUTE" | "PAUSE" | "STOP" | "SIGNAL"
    ) {
        Element::new("roCtrl")
            .with_text("roID", &running_order_id)
            .with_text("storyID", &story_id)
            .with_text("itemID", &item_id)
            .with_text("command", &command)
    } else {
        return Err("control.command: READY, EXECUTE, PAUSE, STOP, SIGNAL or CUE".into());
    };
    send_to(&peer, body).map(|sent| json!({"sent": sent}))
}

/// POST {"status": {ncs, roID, storyID, itemID, objID, channel, status}}: the Tap, as a MOS device, tells an NCS the
/// status of an item (or a story, or the order: roElementStat with element `ITEM`, `STORY` or `RO`).
pub fn send_status(value: &Value) -> Result<Value, String> {
    let newsroom = field(value, "ncs");
    let peer = {
        let current = state();
        current
            .peer(&newsroom)
            .or_else(|| current.peer_by_id(Role::Ncs, &newsroom))
            .map(|peer| peer.name.clone())
            .ok_or_else(|| format!("no NCS {newsroom}"))?
    };
    let (story_id, item_id) = (field(value, "storyID"), field(value, "itemID"));
    let element = if !item_id.is_empty() {
        "ITEM"
    } else if !story_id.is_empty() {
        "STORY"
    } else {
        "RO"
    };
    let body = Element::new("roElementStat")
        .with_attribute("element", element)
        .with_text("roID", &field(value, "roID"))
        .with_optional("storyID", Some(story_id.as_str()))
        .with_text("itemID", &item_id)
        .with_optional("objID", Some(field(value, "objID").as_str()))
        .with_optional("itemChannel", Some(field(value, "channel").as_str()))
        .with_text(
            "status",
            &Some(field(value, "status").to_ascii_uppercase())
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| "PLAY".into()),
        )
        .with_text("time", &now_text());
    send_to(&peer, body).map(|sent| json!({"sent": sent}))
}

/// POST {"object": {…}}: makes or changes one of the Tap's objects ({"xml": "<mosObj>…"} or {objID?, slug, type,
/// `tb`, `dur`, group, abstract, description, air}) and tells each NCS.
pub fn make_object(value: &Value) -> Result<Value, String> {
    let fields = match value["xml"].as_str() {
        Some(text) => xml::parse(text)?,
        None => Element::new("mosObj")
            .with_optional("objID", Some(field(value, "objID").as_str()))
            .with_optional("objSlug", Some(field(value, "slug").as_str()))
            .with_optional("mosAbstract", Some(field(value, "abstract").as_str()))
            .with_optional("objGroup", Some(field(value, "group").as_str()))
            .with_optional(
                "objType",
                Some(field(value, "type").to_ascii_uppercase().as_str()),
            )
            .with_optional("objTB", Some(field(value, "tb").as_str()))
            .with_optional("objDur", Some(field(value, "dur").as_str()))
            .with_optional(
                "objAir",
                Some(field(value, "air").to_ascii_uppercase().as_str()),
            )
            .with_optional("description", Some(field(value, "description").as_str())),
    };
    // a file of the media folder: the object says where the other machines copy it from (profile 6)
    let file = field(value, "file");
    let fields = if file.is_empty() {
        fields
    } else {
        let safe = crate::transfer::safe_name(&file)
            .filter(|safe| safe == &file && crate::transfer::media_folder().join(safe).is_file())
            .ok_or_else(|| {
                format!(
                    "file {file}: not in the media folder {}",
                    crate::transfer::media_folder().display()
                )
            })?;
        let mut with_paths = fields;
        with_paths.take_children("objPaths");
        with_paths.with(crate::transfer::own_paths(&safe))
    };
    let object_id = fields.text_of("objID");
    refuse_offered(&object_id)?;
    let exists = !object_id.is_empty()
        && state()
            .objects
            .iter()
            .any(|object| object.text_of("objID") == object_id);
    let object = create_object(&fields, exists.then_some(object_id.as_str()))?;
    tell_newsroom_peers(object.clone());
    Ok(object.to_json())
}

/// POST {"remove_object": objID}: deletes one of the Tap's objects and tells each NCS (status DELETED).
pub fn remove_object(object_id: &str) -> Result<Value, String> {
    refuse_offered(object_id)?;
    let object = delete_object(object_id)?;
    tell_newsroom_peers(object);
    Ok(json!({"deleted": object_id}))
}

/// The port a body goes on. Why: link.rs queues it there.
pub fn port_for(body: &Element) -> Port {
    port_of(&body.name)
}
