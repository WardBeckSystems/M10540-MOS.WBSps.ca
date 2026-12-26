// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What each MOS (Media Object Server protocol) message does in the Tap, and what answers it.
//!
//! The Tap is two machines at once: a MOS device (it keeps the running orders an NCS (Newsroom Computer System)
//! sends it, and its own objects) and an NCS (it keeps its own running orders, sends them to MOS devices and keeps
//! what they tell of their objects). The kind of a message says which of the two it is for; the few kinds that both
//! use (heartbeat, reqMachInfo, roReq …) go by the IDs in the envelope.
//!
//! An answer goes back on the socket the request came on, with the request's messageID (MOS 4.0, 3.1.5). A request
//! sent again with the same messageID (a retry after a timeout) gets the first answer again and is not done twice.
//!
//! The Tap's own requests (the API (Application Programming Interface)'s "request", "order", "control" …) go out through link.rs, one at a time on
//! each port of each peer.

use crate::message::{now_text, port_of, Message, Port};
use crate::running::RunningOrder;
use crate::xml::{self, Element};
use crate::{event, link, state, Peer, Role};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;

/// The profiles the Tap does (MOS 4.0: 0 basic, 1 objects, 2 running orders, 3 object search and creation, 4 story
/// bodies, 5 item control, 7 story editing by the MOS). Not 6 (redirection): an item keeps the mosID of its device,
/// but the Tap does not pass it on to that device.
pub const PROFILES: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7];
/// The most peers kept that called in by themselves, and the most running orders kept from newsroom systems. Why:
/// a caller must not grow the saved state without limit (business case audit 2026-12-20, security F4).
const MOST_FOUND_PEERS: usize = 64;
const MOST_ORDERS: usize = 256;
/// The most machine descriptions and searchable schemas kept, and the most story bodies of one running order. Why:
/// each is kept under a name that the caller chooses.
const MOST_DESCRIPTIONS: usize = 256;
const MOST_STORY_BODIES: usize = 4096;

/// Keeps `value` under `key` in `map`, unless the key is new and the map holds `most` entries already. Gives false when
/// it was not kept. Why: a caller must not grow the memory without limit (security audit 2026-12-24, #41).
pub(crate) fn keep_at_most<Value>(map: &mut std::collections::BTreeMap<String, Value>, key: String, value: Value, most: usize) -> bool {
    if map.len() >= most && !map.contains_key(&key) {
        return false;
    }
    map.insert(key, value);
    true
}

/// The answers kept for a retry. Why: a request sent again is answered again, not done twice.
const KEPT_ANSWERS: usize = 128;

/// Where a message came from: the socket and the port, and the address of the other end.
#[derive(Clone, Debug)]
pub struct Origin {
    pub port: Port,
    /// The address of the other end, without its port.
    pub address: String,
}

/// The answers given lately, by (the other end's ID, messageID, kind).
static ANSWERED: Mutex<VecDeque<((String, i64, String), Vec<Message>)>> =
    Mutex::new(VecDeque::new());

/// The kinds that only a MOS device takes (the Tap answers as a MOS device).
fn for_device(kind: &str) -> bool {
    matches!(
        kind,
        "roCreate"
            | "roReplace"
            | "roMetadataReplace"
            | "roDelete"
            | "roElementAction"
            | "roStoryAppend"
            | "roStoryInsert"
            | "roStoryReplace"
            | "roStoryMove"
            | "roStoryMoveMultiple"
            | "roStorySwap"
            | "roStoryDelete"
            | "roItemInsert"
            | "roItemReplace"
            | "roItemMoveMultiple"
            | "roItemDelete"
            | "roReadyToAir"
            | "roCtrl"
            | "roItemCue"
            | "roStorySend"
            | "roListAll"
            | "mosReqObj"
            | "mosReqAll"
            | "mosObjCreate"
            | "mosReqObjAction"
            | "mosReqObjList"
            | "mosReqSearchableSchema"
    )
}

/// The kinds that only an NCS takes (the Tap answers as an NCS).
fn for_newsroom(kind: &str) -> bool {
    matches!(
        kind,
        "mosObj"
            | "mosListAll"
            | "mosObjList"
            | "mosListSearchableSchema"
            | "roElementStat"
            | "roItemStat"
            | "mosItemReplace"
            | "roReqAll"
            | "roReqStoryAction"
    )
}

/// Which of its two machines the Tap is for this message, and the ID of the other end.
pub fn side_of(message: &Message) -> (Role, String) {
    let kind = message.kind();
    let settings = state().settings.clone();
    let peer_is_newsroom = if for_device(kind) {
        true
    } else if for_newsroom(kind) {
        false
    } else {
        // heartbeat, reqMachInfo, listMachInfo, roReq, roList, keepAlive and the acknowledgements: by the envelope
        message.mos_id == settings.mos_id || message.newsroom_id != settings.newsroom_id
    };
    if peer_is_newsroom {
        (Role::Ncs, message.newsroom_id.clone())
    } else {
        (Role::Mos, message.mos_id.clone())
    }
}

/// Gives the name of the peer with this role and ID, and makes a found peer (at the address it called from) when
/// there is none. Why: the Tap sends a found NCS its objects (mosReqAll) and its statuses.
pub fn peer_name(role: Role, identifier: &str, address: &str) -> String {
    let mut current = state();
    if let Some(peer) = current.peer_by_id(role, identifier) {
        return peer.name.clone();
    }
    if identifier.is_empty()
        || current
            .settings
            .peers
            .iter()
            .filter(|peer| peer.found)
            .count()
            >= MOST_FOUND_PEERS
    {
        return address.to_string();
    }
    let name = identifier.to_string();
    current.settings.peers.push(Peer {
        name: name.clone(),
        host: address.to_string(),
        role,
        id: identifier.to_string(),
        ports: [10540, 10541, 10542],
        websocket: 0,
        heartbeat_seconds: 0,
        found: true,
    });
    drop(current);
    link::peers_changed();
    event(format!(
        "{} {identifier} called from {address}",
        if role == Role::Ncs {
            "NCS"
        } else {
            "MOS device"
        }
    ));
    name
}

/// An answer to `incoming`: the same envelope and messageID, this body.
fn answer(incoming: &Message, body: Element) -> Message {
    Message::new(
        &incoming.mos_id,
        &incoming.newsroom_id,
        incoming.message_id,
        body,
    )
}

/// roAck with its status ("OK", or why not).
fn running_order_acknowledge(running_order_id: &str, status: &str) -> Element {
    Element::new("roAck")
        .with_text("roID", running_order_id)
        .with_text("roStatus", status)
}

/// mosAck: the object, its revision, `ACK` or `NACK`, and why.
fn object_acknowledge(
    object_id: &str,
    revision: &str,
    acknowledged: bool,
    description: &str,
) -> Element {
    Element::new("mosAck")
        .with_text("objID", object_id)
        .with_text("objRev", revision)
        .with_text("status", if acknowledged { "ACK" } else { "NACK" })
        .with_text("statusDescription", description)
}

/// Takes one message that came in and gives what goes back on its socket.
pub fn receive(origin: &Origin, message: &Message) -> Vec<Message> {
    let (role, identifier) = side_of(message);
    let peer = peer_name(role, &identifier, &origin.address);
    let key = message
        .message_id
        .filter(|_| !crate::message::is_answer(message.kind()))
        .map(|message_id| (identifier.clone(), message_id, message.kind().to_string()));
    if let Some(key) = &key {
        let answered = crate::lock(&ANSWERED);
        if let Some((_, answers)) = answered.iter().find(|(seen, _)| seen == key) {
            let answers = answers.clone();
            drop(answered);
            crate::monitor_row("in", &peer, origin.port, message, "retry: answered again");
            return answers;
        }
    }
    let (answers, did) = match role {
        Role::Ncs => as_device(&peer, message),
        Role::Mos => as_newsroom(&peer, message),
    };
    crate::monitor_row("in", &peer, origin.port, message, &did);
    if let Some(key) = key {
        let mut answered = crate::lock(&ANSWERED);
        answered.push_back((key, answers.clone()));
        while answered.len() > KEPT_ANSWERS {
            answered.pop_front();
        }
    }
    answers
}

/// The messages that both machines take: the profile 0 messages, and those that only tell.
fn common(peer: &str, message: &Message, as_role: Role) -> Option<(Vec<Message>, String)> {
    let body = &message.body;
    Some(match message.kind() {
        "heartbeat" => (
            vec![answer(
                message,
                Element::new("heartbeat").with_text("time", &now_text()),
            )],
            "heartbeat answered".into(),
        ),
        "keepAlive" => (Vec::new(), "kept alive".into()),
        "reqMachInfo" => (
            vec![answer(message, machine_information(as_role))],
            "machine information sent".into(),
        ),
        "listMachInfo" => {
            let identifier = body.text_of("ID");
            let key = if identifier.is_empty() {
                peer.to_string()
            } else {
                identifier
            };
            keep_at_most(&mut state().machines, key, body.clone(), MOST_DESCRIPTIONS);
            (
                Vec::new(),
                format!("{} {}", body.text_of("manufacturer"), body.text_of("model")),
            )
        }
        "mosAck" => (
            Vec::new(),
            format!(
                "{} {}",
                body.text_of("status"),
                body.text_of("statusDescription")
            ),
        ),
        "roAck" => (
            Vec::new(),
            format!("{} {}", body.text_of("roID"), body.text_of("roStatus")),
        ),
        _ => return None,
    })
}

/// listMachInfo of the Tap: the machine, and the profiles it does as this role.
pub fn machine_information(role: Role) -> Element {
    let current = state();
    let identifier = if role == Role::Ncs {
        current.settings.mos_id.clone()
    } else {
        current.settings.newsroom_id.clone()
    };
    let started = current.started();
    drop(current);
    let mut profiles = Element::new("supportedProfiles")
        .with_attribute("deviceType", if role == Role::Ncs { "MOS" } else { "NCS" });
    for profile in 0..8u8 {
        profiles.push(
            Element::text_element(
                "mosProfile",
                if PROFILES.contains(&profile) {
                    "YES"
                } else {
                    "NO"
                },
            )
            .with_attribute("number", &profile.to_string()),
        );
    }
    Element::new("listMachInfo")
        .with_text("manufacturer", "Ward-Beck Systems")
        .with_text("model", "M10540 MOS")
        .with_text("hwRev", "")
        .with_text("swRev", env!("CARGO_PKG_VERSION"))
        .with_text("DOM", "")
        .with_text("SN", &crate::host_name())
        .with_text("ID", &identifier)
        .with_text("time", &now_text())
        .with_text("opTime", &crate::message::time_text(started))
        .with_text("mosRev", "4.0")
        .with(profiles)
}

/// The Tap as a MOS device: a message from an NCS.
fn as_device(peer: &str, message: &Message) -> (Vec<Message>, String) {
    if let Some(done) = common(peer, message, Role::Ncs) {
        return done;
    }
    let body = &message.body;
    let newsroom = message.newsroom_id.clone();
    let running_order_id = body.text_of("roID");
    let key = (newsroom.clone(), running_order_id.clone());
    let running_order_answer = |result: Result<String, String>| -> (Vec<Message>, String) {
        match result {
            Ok(did) => (
                vec![answer(
                    message,
                    running_order_acknowledge(&running_order_id, "OK"),
                )],
                did,
            ),
            Err(why) => (
                vec![answer(
                    message,
                    running_order_acknowledge(&running_order_id, &why),
                )],
                format!("refused: {why}"),
            ),
        }
    };
    let kind = message.kind().to_string();
    match kind.as_str() {
        "roCreate" | "roReplace" => {
            let result = RunningOrder::from_message(body).and_then(|order| {
                let mut current = state();
                if kind == "roCreate" && current.device_orders.contains_key(&key) {
                    return Err(format!("running order {running_order_id} is there already"));
                }
                if !current.device_orders.contains_key(&key)
                    && current.device_orders.len() >= MOST_ORDERS
                {
                    return Err(format!(
                        "{MOST_ORDERS} running orders are kept already: delete one first"
                    ));
                }
                let did = format!("{} stories", order.stories.len());
                current.device_orders.insert(key.clone(), order);
                current.save();
                Ok(did)
            });
            if result.is_ok() {
                follow_order(&key, peer);
            }
            running_order_answer(result)
        }
        "roDelete" => {
            let mut current = state();
            let removed = current.device_orders.remove(&key).is_some();
            if removed {
                current.save();
            }
            drop(current);
            running_order_answer(if removed {
                Ok("deleted".into())
            } else {
                Err(format!("no running order {running_order_id}"))
            })
        }
        "roReq" => {
            let current = state();
            let found = current
                .device_orders
                .get(&key)
                .or_else(|| current.newsroom_orders.get(&running_order_id))
                .map(|order| order.to_message("roList"));
            drop(current);
            match found {
                Some(list) => (vec![answer(message, list)], "listed".into()),
                None => (
                    vec![answer(
                        message,
                        running_order_acknowledge(
                            &running_order_id,
                            &format!("no running order {running_order_id}"),
                        ),
                    )],
                    "no such order".into(),
                ),
            }
        }
        "roList" => {
            // the answer to the Tap's roReq, come in on its own: kept as the order
            let result = RunningOrder::from_message(body).map(|order| {
                let mut current = state();
                if !current.device_orders.contains_key(&key) && current.device_orders.len() >= MOST_ORDERS {
                    return format!("{MOST_ORDERS} running orders are kept already: not kept");
                }
                current.device_orders.insert(key.clone(), order);
                current.save();
                "kept".to_string()
            });
            (Vec::new(), result.unwrap_or_else(|why| why))
        }
        "roListAll" => (
            Vec::new(),
            format!(
                "{} running orders on the NCS",
                body.children_named("ro").count()
            ),
        ),
        "roCtrl" | "roItemCue" => {
            let exists = state().device_orders.contains_key(&key);
            let what = if kind == "roCtrl" {
                body.text_of("command")
            } else {
                format!("CUE {}", body.text_of("roEventType"))
            };
            let place = [body.text_of("storyID"), body.text_of("itemID")]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("/");
            if exists {
                event(format!("{what} {running_order_id} {place}"));
            }
            running_order_answer(if exists {
                Ok(format!("{what} {place}"))
            } else {
                Err(format!("no running order {running_order_id}"))
            })
        }
        "roStorySend" => {
            let mut current = state();
            let result = match current.device_orders.get_mut(&key) {
                Some(order) => {
                    if keep_at_most(&mut order.bodies, body.text_of("storyID"), body.clone(), MOST_STORY_BODIES) {
                        Ok(format!("story {} body", body.text_of("storyID")))
                    } else {
                        Err(format!("{MOST_STORY_BODIES} story bodies are kept already"))
                    }
                }
                None => Err(format!("no running order {running_order_id}")),
            };
            drop(current);
            running_order_answer(result)
        }
        "mosReqObj" => {
            let object_id = body.text_of("objID");
            let found = state()
                .objects
                .iter()
                .find(|object| object.text_of("objID") == object_id)
                .cloned();
            match found {
                Some(object) => (vec![answer(message, object)], "object sent".into()),
                None => (
                    vec![answer(
                        message,
                        object_acknowledge(&object_id, "0", false, "unknown object"),
                    )],
                    "unknown object".into(),
                ),
            }
        }
        "mosReqAll" => {
            let pause: u64 = body.text_of("pause").parse().unwrap_or(0);
            let objects = state().objects.clone();
            let peer = peer.to_string();
            // mosAck first; then mosListAll (pause 0), or each mosObj with the pause between
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                if pause == 0 {
                    let mut list = Element::new("mosListAll");
                    for object in objects {
                        list.push(object);
                    }
                    let _ = send_to(&peer, list);
                } else {
                    for object in objects {
                        let _ = send_to(&peer, object);
                        std::thread::sleep(std::time::Duration::from_secs(pause));
                    }
                }
            });
            (
                vec![answer(message, object_acknowledge("", "", true, ""))],
                format!("all objects to follow (pause {pause})"),
            )
        }
        "mosObjCreate" => match create_object(body, None) {
            Ok(object) => {
                let object_id = object.text_of("objID");
                let peer = peer.to_string();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    let _ = send_to(&peer, object);
                });
                (
                    vec![answer(
                        message,
                        object_acknowledge(&object_id, "1", true, &object_id),
                    )],
                    format!("object {object_id} made"),
                )
            }
            Err(why) => (
                vec![answer(message, object_acknowledge("", "", false, &why))],
                why,
            ),
        },
        "mosReqObjAction" => {
            let operation = body
                .attribute("operation")
                .unwrap_or("")
                .to_ascii_uppercase();
            let object_id = body.attribute("objID").unwrap_or("").to_string();
            let result = match operation.as_str() {
                "NEW" => create_object(body, None),
                "UPDATE" => create_object(body, Some(&object_id)),
                "DELETE" => delete_object(&object_id),
                _ => Err(format!("unknown operation {operation}")),
            };
            match result {
                Ok(object) => {
                    let (object_id, revision) = (object.text_of("objID"), object.text_of("objRev"));
                    tell_newsroom_peers(object);
                    (
                        vec![answer(
                            message,
                            object_acknowledge(&object_id, &revision, true, &object_id),
                        )],
                        format!("{operation} {object_id}"),
                    )
                }
                Err(why) => (
                    vec![answer(
                        message,
                        object_acknowledge(&object_id, "", false, &why),
                    )],
                    why,
                ),
            }
        }
        "mosReqObjList" => {
            let list = search(body);
            let total = list.text_of("listReturnTotal");
            (vec![answer(message, list)], format!("{total} found"))
        }
        "mosReqSearchableSchema" => {
            let mut schema = Element::new("mosListSearchableSchema").with_text("mosSchema", "");
            if let Some(user) = body.attribute("username") {
                schema = schema.with_attribute("username", user);
            }
            (
                vec![answer(message, schema)],
                "no schema: the general search only".into(),
            )
        }
        "roReadyToAir" => {
            let mut current = state();
            let result = match current.device_orders.get_mut(&key) {
                Some(order) => {
                    order.air = Some(body.text_of("roAir"));
                    Ok(format!("air {}", body.text_of("roAir")))
                }
                None => Err(format!("no running order {running_order_id}")),
            };
            drop(current);
            running_order_answer(result)
        }
        _ => {
            // roMetadataReplace, roElementAction and the single-purpose story and item messages
            let mut current = state();
            let result = match current.device_orders.get_mut(&key) {
                Some(order) => match kind.as_str() {
                    "roMetadataReplace" => {
                        order.replace_metadata(body);
                        Ok("fields replaced".to_string())
                    }
                    "roElementAction" => order
                        .element_action(body)
                        .map(|_| body.attribute("operation").unwrap_or("").to_string()),
                    _ if kind.starts_with("roStory") || kind.starts_with("roItem") => {
                        order.legacy_action(body).map(|_| "done".to_string())
                    }
                    _ => Err(format!("{kind}: not a message a MOS device takes")),
                },
                None if kind.starts_with("ro") => {
                    Err(format!("no running order {running_order_id}"))
                }
                None => Err(format!("{kind}: not a message a MOS device takes")),
            };
            if result.is_ok() {
                current.save();
            }
            drop(current);
            if result.is_ok() {
                follow_order(&key, peer);
            }
            if kind.starts_with("ro") {
                running_order_answer(result)
            } else {
                (Vec::new(), result.unwrap_or_else(|why| why))
            }
        }
    }
}

/// Copies the objects of the order's items that another machine holds (profile 6, transfer.rs).
fn follow_order(key: &(String, String), peer: &str) {
    let items: Vec<Element> = state()
        .device_orders
        .get(key)
        .map(|order| {
            order
                .stories
                .iter()
                .flat_map(|story| story.children_named("item").cloned().collect::<Vec<_>>())
                .collect()
        })
        .unwrap_or_default();
    let sender = state()
        .settings
        .peers
        .iter()
        .find(|known| known.name == peer)
        .map(|known| known.host.clone())
        .unwrap_or_default();
    crate::transfer::follow(items, &sender);
}

/// The Tap as an NCS: a message from a MOS device.
fn as_newsroom(peer: &str, message: &Message) -> (Vec<Message>, String) {
    if let Some(done) = common(peer, message, Role::Mos) {
        return done;
    }
    let body = &message.body;
    let mos = message.mos_id.clone();
    let running_order_id = body.text_of("roID");
    match message.kind() {
        "mosObj" => {
            let object_id = body.text_of("objID");
            let revision = body.text_of("objRev");
            let kept = state().received_objects.insert(&mos, body);
            let did = match &kept {
                Ok(()) => format!("{object_id} {}", body.text_of("status")),
                Err(why) => format!("refused: {why}"),
            };
            (
                vec![answer(
                    message,
                    object_acknowledge(
                        &object_id,
                        &revision,
                        kept.is_ok(),
                        kept.err().as_deref().unwrap_or(""),
                    ),
                )],
                did,
            )
        }
        "mosListAll" => {
            let mut current = state();
            let mut count = 0;
            let mut refused = 0;
            let mut why = String::new();
            for object in body.children_named("mosObj") {
                match current.received_objects.insert(&mos, object) {
                    Ok(()) => count += 1,
                    Err(reason) => {
                        refused += 1;
                        why = reason;
                    }
                }
            }
            drop(current);
            let (description, did) = if refused == 0 {
                (String::new(), format!("{count} objects"))
            } else {
                let description = format!("{refused} objects not kept: {why}");
                let did = format!("{count} objects, {description}");
                (description, did)
            };
            (
                vec![answer(
                    message,
                    object_acknowledge("", "", refused == 0, &description),
                )],
                did,
            )
        }
        "mosObjList" => {
            let count = body
                .child("list")
                .map(|list| list.children_named("mosObj").count())
                .unwrap_or(0);
            state().found = Some(body.clone());
            (
                Vec::new(),
                format!("{count} found of {}", body.text_of("listReturnTotal")),
            )
        }
        "mosListSearchableSchema" => {
            keep_at_most(&mut state().schemas, mos, body.text_of("mosSchema"), MOST_DESCRIPTIONS);
            (Vec::new(), "schema".into())
        }
        "roElementStat" | "roItemStat" => {
            let mut current = state();
            let result = match current.newsroom_orders.get_mut(&running_order_id) {
                Some(order) => {
                    order.set_status(body);
                    Ok(format!(
                        "{} {}",
                        body.attribute("element").unwrap_or("ITEM"),
                        body.text_of("status")
                    ))
                }
                None => Err(format!("no running order {running_order_id}")),
            };
            drop(current);
            let did = result.clone().unwrap_or_else(|why| why);
            (
                vec![answer(
                    message,
                    running_order_acknowledge(
                        &running_order_id,
                        result.err().as_deref().unwrap_or("OK"),
                    ),
                )],
                did,
            )
        }
        "mosItemReplace" => {
            let story = body.text_of("storyID");
            let result = match body.child("item") {
                Some(item) => change_own_order(
                    &running_order_id,
                    |order| order.item_replace(&story, item.clone()),
                    || {
                        Element::new("roElementAction")
                            .with_attribute("operation", "REPLACE")
                            .with_text("roID", &running_order_id)
                            .with(
                                Element::new("element_target")
                                    .with_text("storyID", &story)
                                    .with_text("itemID", &item.text_of("itemID")),
                            )
                            .with(Element::new("element_source").with(item.clone()))
                    },
                ),
                None => Err("mosItemReplace with no item".into()),
            };
            let did = result
                .clone()
                .map(|_| format!("item replaced in {story}"))
                .unwrap_or_else(|why| why);
            (
                vec![answer(
                    message,
                    running_order_acknowledge(
                        &running_order_id,
                        result.err().as_deref().unwrap_or("OK"),
                    ),
                )],
                did,
            )
        }
        "roReqAll" => {
            let mut list = Element::new("roListAll");
            for order in state().newsroom_orders.values() {
                list.push(order.summary());
            }
            (
                vec![answer(message, list)],
                "all running orders listed".into(),
            )
        }
        "roReq" => {
            let found = state()
                .newsroom_orders
                .get(&running_order_id)
                .map(|order| order.to_message("roList"));
            match found {
                Some(list) => (vec![answer(message, list)], "listed".into()),
                None => (
                    vec![answer(
                        message,
                        running_order_acknowledge(
                            &running_order_id,
                            &format!("no running order {running_order_id}"),
                        ),
                    )],
                    "no such order".into(),
                ),
            }
        }
        "roList" => {
            let stories = body.children_named("story").count();
            (Vec::new(), format!("{stories} stories listed"))
        }
        "roReqStoryAction" => {
            let result = story_action(body);
            let did = result.clone().unwrap_or_else(|why| why.clone());
            let status = match &result {
                Ok(_) => "OK".to_string(),
                Err(why) => why.clone(),
            };
            let running_order_id = body
                .child("roStorySend")
                .map(|send| send.text_of("roID"))
                .unwrap_or_default();
            (
                vec![answer(
                    message,
                    running_order_acknowledge(&running_order_id, &status),
                )],
                did,
            )
        }
        other => (Vec::new(), format!("{other}: not a message an NCS takes")),
    }
}

/// Changes one of the Tap's own running orders, then sends the change to each MOS device it was sent to. Why: an NCS
/// keeps its devices' copies the same as its own (MOS 4.0, profile 2).
fn change_own_order(
    running_order_id: &str,
    change: impl FnOnce(&mut RunningOrder) -> Result<(), String>,
    as_message: impl FnOnce() -> Element,
) -> Result<(), String> {
    let mut current = state();
    let order = current
        .newsroom_orders
        .get_mut(running_order_id)
        .ok_or_else(|| format!("no running order {running_order_id}"))?;
    change(order)?;
    current.save();
    let peers = current
        .sent_to
        .get(running_order_id)
        .cloned()
        .unwrap_or_default();
    drop(current);
    let body = as_message();
    for peer in peers {
        if let Err(why) = send_to(&peer, body.clone()) {
            event(format!("{running_order_id} to {peer}: {why}"));
        }
    }
    Ok(())
}

/// roReqStoryAction (profile 7): a MOS device asks the Tap, as its NCS, to make, change, move or delete a story.
fn story_action(body: &Element) -> Result<String, String> {
    let operation = body
        .attribute("operation")
        .unwrap_or("")
        .to_ascii_uppercase();
    let send = body
        .child("roStorySend")
        .ok_or("roReqStoryAction with no roStorySend")?;
    let (running_order_id, story_id) = (send.text_of("roID"), send.text_of("storyID"));
    let mut story = Element::new("story")
        .with_text("storyID", &story_id)
        .with_optional("storySlug", send.optional_text("storySlug").as_deref())
        .with_optional("storyNum", send.optional_text("storyNum").as_deref());
    for metadata in send.children_named("mosExternalMetadata") {
        story.push(metadata.clone());
    }
    match operation.as_str() {
        "NEW" => {
            let source = story.clone();
            change_own_order(
                &running_order_id,
                |order| order.insert_stories(None, vec![source]),
                || {
                    Element::new("roElementAction")
                        .with_attribute("operation", "INSERT")
                        .with_text("roID", &running_order_id)
                        .with(Element::new("element_source").with(story.clone()))
                },
            )?;
        }
        "UPDATE" => {
            // the story's fields and body change; its items stay
            let items: Vec<Element> = state()
                .newsroom_orders
                .get(&running_order_id)
                .and_then(|order| {
                    order
                        .stories
                        .iter()
                        .find(|candidate| candidate.text_of("storyID") == story_id)
                })
                .map(|existing| existing.children_named("item").cloned().collect())
                .ok_or_else(|| format!("no story {story_id} in {running_order_id}"))?;
            let mut replacement = story.clone();
            for item in items {
                replacement.push(item);
            }
            let sent = replacement.clone();
            change_own_order(
                &running_order_id,
                |order| order.replace_story(&story_id, vec![replacement]),
                || {
                    Element::new("roElementAction")
                        .with_attribute("operation", "REPLACE")
                        .with_text("roID", &running_order_id)
                        .with(Element::new("element_target").with_text("storyID", &story_id))
                        .with(Element::new("element_source").with(sent))
                },
            )?;
        }
        "DELETE" => {
            change_own_order(
                &running_order_id,
                |order| order.delete_stories(std::slice::from_ref(&story_id)),
                || {
                    Element::new("roElementAction")
                        .with_attribute("operation", "DELETE")
                        .with_text("roID", &running_order_id)
                        .with(Element::new("element_source").with_text("storyID", &story_id))
                },
            )?;
        }
        "MOVE" => {
            // the story goes to the end (the message names no place to go before)
            change_own_order(
                &running_order_id,
                |order| order.move_stories(std::slice::from_ref(&story_id), None),
                || {
                    Element::new("roElementAction")
                        .with_attribute("operation", "MOVE")
                        .with_text("roID", &running_order_id)
                        .with(Element::new("element_source").with_text("storyID", &story_id))
                },
            )?;
        }
        _ => return Err(format!("unknown operation {operation}")),
    }
    let mut current = state();
    if let Some(order) = current.newsroom_orders.get_mut(&running_order_id) {
        order.bodies.insert(story_id.clone(), send.clone());
    }
    Ok(format!("{operation} story {story_id}"))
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
    match existing {
        Some(index) => current.objects[index] = object.clone(),
        None => current.objects.push(object.clone()),
    }
    current.save();
    Ok(object)
}

/// Deletes one of the Tap's objects, and gives it as it goes (status DELETED).
fn delete_object(object_id: &str) -> Result<Element, String> {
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

/// Sends a body to a peer, in the envelope of the Tap's role to it, with the next messageID.
pub fn send_to(peer: &str, body: Element) -> Result<i64, String> {
    let mut current = state();
    let peer_settings = current
        .peer(peer)
        .cloned()
        .ok_or_else(|| format!("no peer {peer}"))?;
    let (mos_id, newsroom_id) = peer_settings.envelope(&current.settings);
    let message_id = if body.name == "keepAlive" {
        None
    } else {
        Some(current.message_id())
    };
    drop(current);
    let message = Message::new(&mos_id, &newsroom_id, message_id, body);
    link::send(peer, message)?;
    Ok(message_id.unwrap_or(0))
}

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
                .with_text("queryID", &Some(field(ask, "queryID")).filter(|text| !text.is_empty()).unwrap_or_else(|| format!("{:.0}", wbs_common::now_f64() * 1000.0)))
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
    let object = delete_object(object_id)?;
    tell_newsroom_peers(object);
    Ok(json!({"deleted": object_id}))
}

/// The port a body goes on. Why: link.rs queues it there.
pub fn port_for(body: &Element) -> Port {
    port_of(&body.name)
}
