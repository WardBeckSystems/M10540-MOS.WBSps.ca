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
//!
//! The parts: this file (which of the two machines a message is for, the retries, and the messages that both take),
//! device.rs (the Tap as a MOS device), newsroom.rs (the Tap as an NCS) and api.rs (what the API asks to be sent or
//! kept).

mod api;
mod device;
mod newsroom;

pub use api::{make_object, make_order, port_for, remove_object, request, send_control, send_order, send_raw, send_status};
pub use device::{create_object, search};
pub(crate) use device::{delete_object, tell_newsroom_peers};

use crate::message::{now_text, Message, Port};
use crate::xml::Element;
use crate::{event, link, state, Peer, Role};
use std::collections::VecDeque;
use std::sync::Mutex;

/// The profiles that the Tap announces (MOS 4.0: 0 basic, 1 objects, 2 running orders, 3 object search and creation, 4 story
/// bodies, 5 item control, 7 story editing by the MOS).
///
/// Not 6 (redirection), although transfer.rs copies some objects. MOS 4.0, 2.7 asks "at a minimum, automated transfer of
/// objects between machines of the same family". The Tap copies only from the machine that sent the running order, and that
/// is the newsroom system: an object on another Tap is refused. The recordings of the Tap have no `<objPaths>`, and a
/// profile 6 machine has a fully qualified identifier, which the Tap's ncsID is not and its mosID need not be.
pub const PROFILES: [u8; 7] = [0, 1, 2, 3, 4, 5, 7];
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
        Role::Ncs => device::as_device(&peer, message),
        Role::Mos => newsroom::as_newsroom(&peer, message),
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
