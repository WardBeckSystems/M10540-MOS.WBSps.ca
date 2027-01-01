// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MOS (Media Object Server protocol, mosprotocol.com) in the Tap, both ways: the Tap is a MOS device to newsroom
//! systems and a newsroom system to MOS devices (user, 2026-12-20: "https://mosprotocol.com/current-version/ i
//! would like to add a full MOS protocol in and out").
//!
//! - In, as a MOS device: an NCS (Newsroom Computer System: ENPS, iNEWS, Octopus, OpenMedia …) sends this Tap its
//!   running orders (the rundowns: roCreate, roReplace, roElementAction …, every change of profiles 2 and 4), plays
//!   them (roCtrl, roItemCue, roReadyToAir) and asks for the Tap's objects (mosReqObj, mosReqAll, the searches of
//!   profile 3). Each is answered as the specification says (roAck, mosAck, roList, mosObj, mosListAll, mosObjList …).
//! - Out, as an NCS: the Tap keeps its own running orders and sends them to MOS devices (character generators,
//!   video servers, prompters), asks for their objects and their machine information, cues and plays items, and
//!   takes what they push (mosObj, mosListAll, roElementStat, mosItemReplace).
//! - Profile 0 both ways: heartbeat, reqMachInfo / listMachInfo, keepAlive (4.0).
//!
//! The transports: MOS 2.8.5 on TCP (Transmission Control Protocol), the lower port 10540, the upper 10541 and the
//! query port 10542 (WBS_MOS_LOWER, WBS_MOS_UPPER, WBS_MOS_QUERY), in UCS-2 (the two-byte Universal Character Set)
//! high byte first, one answer awaited at a time on each port; and MOS 4.0 on a WebSocket at
//! ws://<host>:10543/mos/Communication?mosID=…&ncsID=…&channel=mom|ro|aux (WBS_MOS_WEBSOCKET; plain ws://, no TLS
//! (Transport Layer Security) here). The Tap listens on all of them and answers each message by what it is, so it
//! can be a MOS device and an NCS at once, even to itself.
//!
//! Files: xml.rs (the XML (Extensible Markup Language) reader and writer), wire.rs (the encoding and the message
//! ends), message.rs (the envelope, the kinds and their ports, the times), running.rs (a running order and its
//! changes), handle/ (what each message does and what answers it: as a MOS device, as an NCS, and for the API),
//! received.rs (the objects devices told of, within limits), link.rs (the sockets: the listeners and one sender per
//! peer and port), assets/ (the recordings of the Tap as objects, and their lines), plugin.rs (the Tap host).
//!
//! API (Application Programming Interface):
//!   GET  /api/mos                     {settings, serving, peers, device: {orders, objects}, ncs: {orders, objects, machines, found}, events, counts}
//!   GET  /api/mos?order=<roID>[&ncs=<ncsID>]   one running order whole (from an NCS when ncs= is given, else the Tap's own)
//!   GET  /api/mos/monitor?since=n     {rows: [{`n`, `t`, `dir`, peer, port, kind, id, text, did}], next, paused}
//!   GET  /api/mos/timeline?since=ms   {now_ms, marks: [{at_ms, `dir`, peer, kind, roID, storyID, itemID, text, refused}]}: the
//!                                     messages that mean something (not heartbeats, keepAlives or plain ACKs), for the
//!                                     loudness timeline (user, 2026-12-20: "mos events should show up on the timeline")
//!   POST /api/mos                     {"settings": {mos_id, ncs_id, heartbeat_seconds}} | {"peer": {name, host, role, id, lower, upper, query, websocket}}
//!                                     | {"remove_peer": name} | {"send": {peer, xml}} | {"request": {peer, kind, …}}
//!                                     | {"order": {…, "peer": name}} | {"order_send": {roID, peer, kind}} | {"control": {peer, roID, storyID, itemID, command}}
//!                                     | {"object": {…}} | {"remove_object": objID} | {"status": {ncs, roID, storyID, itemID, status}}
//!   GET, POST /api/mos/assets         the recordings and clips of the Tap in the rundowns: assets/mod.rs
//!   POST /api/mos/monitor             {"pause": `bool`} | {"clear": true}
//!
//! The settings, the peers, the Tap's objects and all running orders are kept in mos.json beside the log.

pub mod assets;
mod body;
pub mod handle;
pub mod link;
pub mod message;
mod plugin;
pub mod received;
pub mod running;
pub mod transfer;
pub mod wire;
pub mod xml;
pub use plugin::plug;

use message::{Message, Port};
use received::ReceivedObjects;
use running::RunningOrder;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard, OnceLock};
use wbs_common::now_seconds;
use xml::Element;

/// The monitor keeps this many rows, and none older than five minutes (the analysers' rule).
const ROWS: usize = 2000;
const ROW_AGE: f64 = 300.0;
/// The events kept.
const EVENTS: usize = 60;
/// The longest message text a monitor row keeps.
const ROW_TEXT: usize = 16 * 1024;
/// The timeline marks kept (the loudness chart shows at most its own span).
const MARKS: usize = 2000;

pub(crate) fn lock<Guarded>(mutex: &Mutex<Guarded>) -> MutexGuard<'_, Guarded> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reads a port number from the environment, else the default.
fn port_from(variable: &str, default: u16) -> u16 {
    std::env::var(variable)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(default)
}

/// The number of each TCP port the Tap listens on.
pub fn listen_port(port: Port) -> u16 {
    match port {
        Port::Lower => port_from("WBS_MOS_LOWER", 10540),
        Port::Upper => port_from("WBS_MOS_UPPER", 10541),
        Port::Query => port_from("WBS_MOS_QUERY", 10542),
    }
}

/// The port of the MOS 4.0 WebSocket.
pub fn websocket_port() -> u16 {
    port_from("WBS_MOS_WEBSOCKET", 10543)
}

/// What a peer is to the Tap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The peer is an NCS: the Tap is its MOS device.
    Ncs,
    /// The peer is a MOS device: the Tap is its NCS.
    Mos,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Ncs => "ncs",
            Role::Mos => "mos",
        }
    }
}

/// One machine the Tap talks MOS with.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    /// Its name in the face.
    pub name: String,
    /// Its address.
    pub host: String,
    pub role: Role,
    /// Its own MOS ID (a MOS device) or NCS ID (an NCS).
    pub id: String,
    /// Its lower, upper and query ports.
    pub ports: [u16; 3],
    /// 0: MOS 2.8.5 on TCP; else the port of its MOS 4.0 WebSocket.
    pub websocket: u16,
    /// Send a heartbeat when the link has been quiet this long (0: never).
    pub heartbeat_seconds: u64,
    /// Made from a connection, not by hand (an NCS that called in): not saved.
    pub found: bool,
}

impl Peer {
    /// The port number of a MOS port on this peer.
    pub fn port_number(&self, port: Port) -> u16 {
        self.ports[port as usize]
    }

    /// The envelope's IDs for a message to this peer: (mosID, ncsID).
    pub fn envelope(&self, settings: &Settings) -> (String, String) {
        match self.role {
            Role::Ncs => (settings.mos_id.clone(), self.id.clone()),
            Role::Mos => (self.id.clone(), settings.newsroom_id.clone()),
        }
    }

    fn to_json(&self) -> Value {
        json!({"name": self.name, "host": self.host, "role": self.role.name(), "id": self.id, "lower": self.ports[0], "upper": self.ports[1], "query": self.ports[2],
               "websocket": self.websocket, "heartbeat_seconds": self.heartbeat_seconds, "found": self.found})
    }

    fn from_json(value: &Value) -> Result<Peer, String> {
        let text = |key: &str| value[key].as_str().map(str::trim).unwrap_or("").to_string();
        let number = |key: &str, default: u16| {
            value[key]
                .as_u64()
                .filter(|number| (1..=65535).contains(number))
                .map(|number| number as u16)
                .unwrap_or(default)
        };
        let role = match value["role"].as_str() {
            Some("ncs") => Role::Ncs,
            Some("mos") => Role::Mos,
            _ => return Err("peer.role: \"ncs\" (it sends the Tap running orders) or \"mos\" (the Tap sends it running orders)".into()),
        };
        let peer = Peer {
            name: Some(text("name"))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| text("id")),
            host: text("host"),
            role,
            id: text("id"),
            ports: [
                number("lower", 10540),
                number("upper", 10541),
                number("query", 10542),
            ],
            websocket: value["websocket"]
                .as_u64()
                .filter(|number| *number <= 65535)
                .unwrap_or(0) as u16,
            heartbeat_seconds: value["heartbeat_seconds"].as_u64().unwrap_or(30),
            found: false,
        };
        if peer.host.is_empty() || peer.id.is_empty() || peer.name.is_empty() {
            return Err("peer: host and id (its MOS ID or NCS ID) are needed".into());
        }
        Ok(peer)
    }
}

/// The settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The Tap's MOS ID (as a MOS device).
    pub mos_id: String,
    /// The Tap's NCS ID (as an NCS).
    pub newsroom_id: String,
    pub peers: Vec<Peer>,
    /// A peer that was set by hand may take its waiting messages over a passive connection only from its own address.
    /// Off as delivered: a peer behind address translation calls from another address.
    pub check_peer_address: bool,
}

impl Settings {
    /// Tells if a passive connection from `address` may carry the waiting messages of the peer with this role and ID.
    ///
    /// Why: with `check_peer_address` on, only the address of a peer that was set by hand gets its messages; a peer
    /// that was found by its own call, or that is not known, is not checked (its address is the one it called from).
    pub fn passive_allowed(&self, role: Role, identifier: &str, address: &str) -> bool {
        if !self.check_peer_address {
            return true;
        }
        let Some(peer) = self.peers.iter().find(|peer| peer.role == role && peer.id == identifier && !peer.found) else { return true };
        let Ok(caller) = address.parse::<std::net::IpAddr>() else { return false };
        if let Ok(set) = peer.host.parse::<std::net::IpAddr>() {
            return set == caller;
        }
        // A peer that was set by its name: one of the addresses of that name.
        std::net::ToSocketAddrs::to_socket_addrs(&(peer.host.as_str(), 0)).is_ok_and(|mut addresses| addresses.any(|resolved| resolved.ip() == caller))
    }
}

/// One line of the monitor.
struct Row {
    sequence: u64,
    time: f64,
    direction: &'static str,
    peer: String,
    port: Port,
    kind: String,
    message_id: Option<i64>,
    text: String,
    did: String,
}

/// Everything MOS keeps.
pub(crate) struct State {
    pub settings: Settings,
    /// Running orders that NCSs sent the Tap, by (ncsID, roID).
    pub device_orders: BTreeMap<(String, String), RunningOrder>,
    /// The Tap's own objects (as a MOS device), each a <mosObj>.
    pub objects: Vec<Element>,
    /// What the objects stand for that are recordings or clips of the Tap, by objID (assets/), and the player their lines use.
    pub offers: BTreeMap<String, assets::Offer>,
    pub cue_player: Option<u64>,
    /// The Tap's own running orders (as an NCS), by roID, and the peers each was sent to.
    pub newsroom_orders: BTreeMap<String, RunningOrder>,
    pub sent_to: BTreeMap<String, Vec<String>>,
    /// Objects that MOS devices told the Tap of, by (mosID, objID).
    pub received_objects: ReceivedObjects,
    /// The copies of other machines' objects (profile 6), by "mosID/objID".
    pub transfers: BTreeMap<String, Value>,
    /// listMachInfo of each peer, by its ID.
    pub machines: BTreeMap<String, Element>,
    /// The last search answer (mosObjList), and the searchable schemas by mosID.
    pub found: Option<Element>,
    pub schemas: BTreeMap<String, String>,
    pub events: VecDeque<(f64, String)>,
    rows: VecDeque<Row>,
    /// The timeline's marks, oldest first, each with its at_ms.
    marks: VecDeque<Value>,
    sequence: u64,
    paused: bool,
    pub counts: BTreeMap<&'static str, u64>,
    next_message_id: i64,
    started: f64,
}

fn save_path() -> std::path::PathBuf {
    std::env::var("WBS_MOS_FILE")
        .map(Into::into)
        .unwrap_or_else(|_| wbs_log::log_path().with_file_name("mos.json"))
}

/// The machine's name, for the default IDs.
fn host_name() -> String {
    wbs_sdp::host_name().to_lowercase()
}

pub(crate) fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    lock(STATE.get_or_init(|| Mutex::new(load())))
}

/// Reads mos.json, or starts empty.
fn load() -> State {
    let saved: Value = std::fs::read_to_string(save_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    let host = host_name();
    let settings = Settings {
        mos_id: saved["mos_id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("wbs.{host}.mos")),
        newsroom_id: saved["ncs_id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("wbs.{host}.ncs")),
        peers: saved["peers"]
            .as_array()
            .map(|peers| {
                peers
                    .iter()
                    .filter_map(|peer| Peer::from_json(peer).ok())
                    .collect()
            })
            .unwrap_or_default(),
        check_peer_address: saved["check_peer_address"].as_bool().unwrap_or(false),
    };
    let elements = |key: &str| -> Vec<Element> {
        saved[key]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .filter_map(|text| xml::parse(text).ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut device_orders = BTreeMap::new();
    for entry in saved["device_orders"].as_array().into_iter().flatten() {
        if let (Some(newsroom), Some(Ok(order))) = (
            entry["ncs"].as_str(),
            entry["xml"]
                .as_str()
                .map(|text| xml::parse(text).and_then(|body| RunningOrder::from_message(&body))),
        ) {
            device_orders.insert((newsroom.to_string(), order.id()), order);
        }
    }
    let newsroom_orders = elements("ncs_orders")
        .iter()
        .filter_map(|body| RunningOrder::from_message(body).ok())
        .map(|order| (order.id(), order))
        .collect();
    State {
        settings,
        device_orders,
        objects: elements("objects"),
        offers: saved["offers"]
            .as_object()
            .map(|offers| offers.iter().filter_map(|(identifier, offer)| Some((identifier.clone(), assets::Offer::from_json(offer)?))).collect())
            .unwrap_or_default(),
        cue_player: saved["cue_player"].as_u64(),
        newsroom_orders,
        sent_to: serde_json::from_value(saved["sent_to"].clone()).unwrap_or_default(),
        received_objects: ReceivedObjects::default(),
        transfers: BTreeMap::new(),
        machines: BTreeMap::new(),
        found: None,
        schemas: BTreeMap::new(),
        events: VecDeque::new(),
        rows: VecDeque::new(),
        marks: VecDeque::new(),
        sequence: 0,
        paused: false,
        counts: BTreeMap::new(),
        next_message_id: saved["next_message_id"]
            .as_i64()
            .filter(|identifier| (1..=i64::from(i32::MAX)).contains(identifier))
            .unwrap_or(1),
        started: now_seconds(),
    }
}

impl State {
    /// Gives the room of one of the Tap's own running orders beside its others.
    pub(crate) fn room_of_own_order(&self, running_order_id: &str) -> running::Room {
        running::room_beside(self.newsroom_orders.iter().filter(|(other, _)| *other != running_order_id).map(|(_, order)| order))
    }

    /// Writes mos.json. Why: the peers, the objects and the running orders outlive a restart.
    pub fn save(&self) {
        let saved = json!({
            "mos_id": self.settings.mos_id,
            "ncs_id": self.settings.newsroom_id,
            "check_peer_address": self.settings.check_peer_address,
            "peers": self.settings.peers.iter().filter(|peer| !peer.found).map(Peer::to_json).collect::<Vec<_>>(),
            "objects": self.objects.iter().map(Element::to_xml).collect::<Vec<_>>(),
            "offers": self.offers.iter().map(|(identifier, offer)| (identifier.clone(), offer.to_json())).collect::<Map<String, Value>>(),
            "cue_player": self.cue_player,
            "device_orders": self.device_orders.iter().map(|((newsroom, _), order)| json!({"ncs": newsroom, "xml": order.to_message("roList").to_xml()})).collect::<Vec<_>>(),
            "ncs_orders": self.newsroom_orders.values().map(|order| order.to_message("roList").to_xml()).collect::<Vec<_>>(),
            "sent_to": self.sent_to,
            // the last messageID outlives a restart (MOS 4.0, 3.1.5: "the last used messageID must be persistent")
            "next_message_id": self.next_message_id,
        });
        if let Err(write_error) = std::fs::write(
            save_path(),
            serde_json::to_string_pretty(&saved).unwrap_or_default(),
        ) {
            wbs_log::warn(
                "MOS",
                &format!("save {}: {write_error}", save_path().display()),
            );
        }
    }

    /// Gives the next message ID (1 … 2 147 483 647, then 1 again).
    pub fn message_id(&mut self) -> i64 {
        let identifier = self.next_message_id;
        self.next_message_id = if identifier >= i64::from(i32::MAX) {
            1
        } else {
            identifier + 1
        };
        identifier
    }

    /// Counts one of something (in, out, bad, nack …).
    pub fn count(&mut self, what: &'static str) {
        *self.counts.entry(what).or_insert(0) += 1;
    }

    /// The peer of this name.
    pub fn peer(&self, name: &str) -> Option<&Peer> {
        self.settings.peers.iter().find(|peer| peer.name == name)
    }

    /// The peer that has this MOS ID or NCS ID in this role.
    pub fn peer_by_id(&self, role: Role, identifier: &str) -> Option<&Peer> {
        self.settings
            .peers
            .iter()
            .find(|peer| peer.role == role && peer.id == identifier)
    }

    /// The seconds since the Tap started MOS.
    pub fn started(&self) -> f64 {
        self.started
    }
}

/// Notes an event: in the log and in the face's list.
pub(crate) fn event(message: String) {
    wbs_log::information("MOS", &message);
    let mut current = state();
    current.events.push_back((now_seconds(), message));
    while current.events.len() > EVENTS {
        current.events.pop_front();
    }
}

/// Puts a message on the monitor: `direction` "in" or "out", the peer, the port, what was done with it.
pub(crate) fn monitor_row(
    direction: &'static str,
    peer: &str,
    port: Port,
    message: &Message,
    did: &str,
) {
    let mark = timeline_mark(direction, peer, message, did);
    let mut current = state();
    current.count(if direction == "in" { "in" } else { "out" });
    if let Some(mark) = mark {
        current.marks.push_back(mark);
        while current.marks.len() > MARKS {
            current.marks.pop_front();
        }
    }
    current.sequence += 1;
    if current.paused {
        return;
    }
    let mut text = message.to_xml();
    if text.len() > ROW_TEXT {
        let cut = (0..=ROW_TEXT)
            .rev()
            .find(|at| text.is_char_boundary(*at))
            .unwrap_or(0);
        text.truncate(cut);
        text.push('…');
    }
    let now = now_seconds();
    let sequence = current.sequence;
    current.rows.push_back(Row {
        sequence,
        time: now,
        direction,
        peer: peer.to_string(),
        port,
        kind: message.kind().to_string(),
        message_id: message.message_id,
        text,
        did: did.to_string(),
    });
    while current.rows.len() > ROWS
        || current
            .rows
            .front()
            .is_some_and(|oldest| now - oldest.time > ROW_AGE)
    {
        current.rows.pop_front();
    }
}

/// Gives the timeline mark of a message, or None for the housekeeping (heartbeat, keepAlive, machine information,
/// an `ACK`). A `NACK`, or a roAck that is not OK, is a mark, marked refused.
fn timeline_mark(direction: &str, peer: &str, message: &Message, did: &str) -> Option<Value> {
    let body = &message.body;
    let kind = message.kind();
    let refused = match kind {
        "mosAck" => body.text_of("status") == "NACK",
        "roAck" => !matches!(body.text_of("roStatus").as_str(), "OK" | "ACK" | ""),
        _ => false,
    };
    if matches!(
        kind,
        "heartbeat" | "keepAlive" | "reqMachInfo" | "listMachInfo"
    ) || (matches!(kind, "mosAck" | "roAck") && !refused)
    {
        return None;
    }
    let text = match kind {
        "roCtrl" => body.text_of("command"),
        "roItemCue" => format!("CUE {}", body.text_of("roEventType")),
        "roElementStat" | "roItemStat" => body.text_of("status"),
        "roReadyToAir" => body.text_of("roAir"),
        "roElementAction" | "mosReqObjAction" | "roReqStoryAction" => {
            body.attribute("operation").unwrap_or("").to_string()
        }
        "roCreate" | "roReplace" | "roList" => body.text_of("roSlug"),
        "mosObj" => format!("{} {}", body.text_of("objSlug"), body.text_of("status")),
        "mosAck" => body.text_of("statusDescription"),
        "roAck" => body.text_of("roStatus"),
        _ => String::new(),
    };
    let at_milliseconds = (now_seconds() * 1000.0).round() as u64;
    Some(
        json!({"at_ms": at_milliseconds, "dir": direction, "peer": peer, "kind": kind, "roID": body.text_of("roID"), "storyID": body.text_of("storyID"),
                "itemID": body.text_of("itemID"), "text": text, "did": did, "refused": refused}),
    )
}

/// GET /api/mos/timeline?since=ms: the marks after `since` (Tap clock, milliseconds), and the Tap's clock now.
pub fn timeline(query: &str) -> Value {
    let since: u64 = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("since="))
        .and_then(|text| text.parse().ok())
        .unwrap_or(0);
    let current = state();
    let marks: Vec<Value> = current
        .marks
        .iter()
        .filter(|mark| mark["at_ms"].as_u64().unwrap_or(0) > since)
        .cloned()
        .collect();
    json!({"now_ms": (now_seconds() * 1000.0).round() as u64, "marks": marks})
}

/// Starts the listeners and the senders of the saved peers. The plugin calls it once, when the Tap starts.
pub fn start() {
    // reads mos.json now, before the first connection
    drop(state());
    link::start();
}

/// The devices for GET /api/plugins: the MOS device side and the NCS side.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let current = state();
    let serving = link::serving();
    let count = |what: &str| current.counts.get(what).copied().unwrap_or(0);
    vec![
        wbs_plugin::Device {
            id: "device".into(),
            label: "MOS DEVICE".into(),
            kind: "mos-device".into(),
            on: serving.iter().any(|(_, served)| *served),
            endpoints: vec!["/api/mos".into(), "/api/mos/monitor".into()],
            extra: json!({"mos_id": current.settings.mos_id, "orders": current.device_orders.len(), "objects": current.objects.len(), "in": count("in"), "out": count("out")}),
            ..Default::default()
        },
        wbs_plugin::Device {
            id: "ncs".into(),
            label: "MOS NCS".into(),
            kind: "mos-ncs".into(),
            on: serving.iter().any(|(_, served)| *served),
            endpoints: vec!["/api/mos".into()],
            extra: json!({"ncs_id": current.settings.newsroom_id, "orders": current.newsroom_orders.len(), "peers": current.settings.peers.len()}),
            ..Default::default()
        },
    ]
}

/// GET /api/mos
pub fn status(query: &str) -> Value {
    let parameter = |name: &str| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
            .map(wbs_common::percent_decode)
    };
    let current = state();
    if let Some(order) = parameter("order") {
        let found = match parameter("ncs") {
            Some(newsroom) => current.device_orders.get(&(newsroom, order.clone())),
            None => current.newsroom_orders.get(&order),
        };
        return found
            .map(RunningOrder::to_json)
            .unwrap_or_else(|| json!({"error": format!("no running order {order}")}));
    }
    let links = link::links();
    let peers: Vec<Value> = current
        .settings
        .peers
        .iter()
        .map(|peer| {
            let mut value = peer.to_json();
            value["links"] = links.get(&peer.name).cloned().unwrap_or(Value::Null);
            value["machine"] = current
                .machines
                .get(&peer.id)
                .map(Element::to_json)
                .unwrap_or(Value::Null);
            value
        })
        .collect();
    let order_line = |order: &RunningOrder| {
        json!({"roID": order.id(), "slug": order.slug(), "stories": order.stories.len(), "items": order.stories.iter().map(|story| story.children_named("item").count()).sum::<usize>(),
                                                   "air": order.air, "status": order.statuses.get("").map(|(word, _)| word.clone()), "changed": order.changed})
    };
    json!({
        "settings": {"mos_id": current.settings.mos_id, "ncs_id": current.settings.newsroom_id, "check_peer_address": current.settings.check_peer_address},
        "serving": link::serving().iter().map(|(what, served)| json!({"what": what, "serving": served})).collect::<Vec<_>>(),
        "ports": {"lower": listen_port(Port::Lower), "upper": listen_port(Port::Upper), "query": listen_port(Port::Query), "websocket": websocket_port()},
        "profiles": handle::PROFILES,
        "peers": peers,
        "device": {
            "orders": current.device_orders.iter().map(|((newsroom, _), order)| { let mut line = order_line(order); line["ncs"] = json!(newsroom); line }).collect::<Vec<_>>(),
            "objects": current.objects.iter().map(Element::to_json).collect::<Vec<_>>(),
        },
        "ncs": {
            "orders": current.newsroom_orders.values().map(|order| { let mut line = order_line(order); line["sent_to"] = json!(current.sent_to.get(&order.id()).cloned().unwrap_or_default()); line }).collect::<Vec<_>>(),
            "objects": current.received_objects.entries().map(|((mos, _), object)| { let mut value = object.to_json(); value["@mos"] = json!(mos); value }).collect::<Vec<_>>(),
            "found": current.found.as_ref().map(Element::to_json),
            "schemas": current.schemas,
            "transfers": current.transfers.values().collect::<Vec<_>>(),
            "media": {"folder": transfer::media_folder(), "base": transfer::media_base()},
        },
        "counts": current.counts,
        "events": current.events.iter().rev().map(|(time, message)| json!({"t": time, "msg": message})).collect::<Vec<_>>(),
    })
}

/// GET /api/mos/monitor?since=n
pub fn monitor(query: &str) -> Value {
    let since: u64 = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("since="))
        .and_then(|text| text.parse().ok())
        .unwrap_or(0);
    let current = state();
    let rows: Vec<Value> = current
        .rows
        .iter()
        .filter(|row| row.sequence > since)
        .map(|row| json!({"n": row.sequence, "t": row.time, "dir": row.direction, "peer": row.peer, "port": row.port.name(), "kind": row.kind, "id": row.message_id, "text": row.text, "did": row.did}))
        .collect();
    let rows: Vec<Value> = if since == 0 {
        rows.iter().rev().take(200).rev().cloned().collect()
    } else {
        rows
    };
    json!({"rows": rows, "next": current.sequence, "paused": current.paused, "now": now_seconds()})
}

/// POST /api/mos/monitor
pub fn post_monitor(request: &Map<String, Value>) -> Result<Value, String> {
    let mut current = state();
    if let Some(pause) = request.get("pause").and_then(Value::as_bool) {
        current.paused = pause;
    }
    if request.get("clear").and_then(Value::as_bool) == Some(true) {
        current.rows.clear();
    }
    Ok(json!({"next": current.sequence, "paused": current.paused, "rows": []}))
}

/// POST /api/mos
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    if let Some(settings) = request.get("settings") {
        let mut current = state();
        for (key, field) in [("mos_id", 0), ("ncs_id", 1)] {
            if let Some(text) = settings[key]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                if text.len() > 128 {
                    return Err(format!("{key}: at most 128 characters"));
                }
                if field == 0 {
                    current.settings.mos_id = text.to_string()
                } else {
                    current.settings.newsroom_id = text.to_string()
                }
            }
        }
        match &settings["check_peer_address"] {
            Value::Null => {}
            Value::Bool(wanted) => current.settings.check_peer_address = *wanted,
            _ => return Err("check_peer_address: true or false".into()),
        }
        current.save();
    }
    if let Some(peer) = request.get("peer") {
        let peer = Peer::from_json(peer)?;
        let name = peer.name.clone();
        {
            let mut current = state();
            current
                .settings
                .peers
                .retain(|existing| existing.name != name);
            current.settings.peers.push(peer);
            current.save();
        }
        link::peers_changed();
        event(format!("peer {name} kept"));
    }
    if let Some(name) = request.get("remove_peer").and_then(Value::as_str) {
        {
            let mut current = state();
            let device_id = current
                .peer(name)
                .filter(|peer| peer.role == Role::Mos)
                .map(|peer| peer.id.clone());
            current
                .settings
                .peers
                .retain(|existing| existing.name != name);
            // the objects a removed device told of go with it, unless another peer is that device too
            if let Some(device_id) = device_id {
                if current.peer_by_id(Role::Mos, &device_id).is_none() {
                    current.received_objects.remove_device(&device_id);
                }
            }
            current.save();
        }
        link::peers_changed();
        event(format!("peer {name} removed"));
    }
    if let Some(send) = request.get("send") {
        let peer = send["peer"].as_str().ok_or("send.peer: a peer's name")?;
        let text = send["xml"]
            .as_str()
            .ok_or("send.xml: the message body, or a whole <mos> message")?;
        return handle::send_raw(peer, text).map(|sent| json!({"sent": sent}));
    }
    if let Some(ask) = request.get("request") {
        return handle::request(ask).map(|sent| json!({"sent": sent}));
    }
    if let Some(order) = request.get("order") {
        return handle::make_order(order);
    }
    if let Some(order_send) = request.get("order_send") {
        return handle::send_order(order_send);
    }
    if let Some(control) = request.get("control") {
        return handle::send_control(control);
    }
    if let Some(object) = request.get("object") {
        return handle::make_object(object);
    }
    if let Some(identifier) = request.get("remove_object").and_then(Value::as_str) {
        return handle::remove_object(identifier);
    }
    if let Some(status_request) = request.get("status") {
        return handle::send_status(status_request);
    }
    Ok(status(""))
}

#[cfg(test)]
mod tests;
