// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sockets of MOS (Media Object Server protocol): the Tap's listeners and its connections to each peer.
//!
//! - Listeners: TCP (Transmission Control Protocol) on the lower, upper and query ports (10540, 10541, 10542), and
//!   the MOS 4.0 WebSocket (10543, /mos/Communication?mosID=…&ncsID=…&channel=mom|ro|aux[&passive=true]). Each
//!   connection that comes in has its own thread: it reads messages, answers each on the same socket, and closes
//!   when the other end does.
//! - Senders: one queue for each peer and port. Its thread connects when there is something to send, sends one
//!   message, and waits for its answer before the next (MOS 2.8.5, 3.1: one message at a time on each port). No
//!   answer in ANSWER_SECONDS: the connection is dropped, made again and the message sent again with the same
//!   messageID, up to TRIES times. A quiet link to a peer with heartbeat_seconds sends a heartbeat; a quiet
//!   WebSocket a keepAlive (4.0) every KEEP_ALIVE_SECONDS.
//! - Both ways on one socket: a request that comes in on the Tap's own connection is answered there too, and in
//!   passive mode (MOS 4.0) a peer that dialled in with passive=true is sent the Tap's own messages on that socket.

use wbs_common::limit::{ConnectionLimit, MAXIMUM_CONNECTIONS};
use crate::handle::{self, Origin};
use crate::message::{is_answer, Message, Port};
use crate::wire::{Decoder, Encoding, NOT_MOS};
use crate::{event, listen_port, lock, state, websocket_port, Role};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a sent message waits for its answer.
pub const ANSWER_SECONDS: u64 = 10;
/// How many times a message goes before the Tap gives up on it.
pub const TRIES: u32 = 3;
/// The quiet time after which a WebSocket gets a keepAlive (4.0: no faster than every 30 seconds).
const KEEP_ALIVE_SECONDS: u64 = 30;
/// The time after which a connection of a caller that says nothing is closed.
///
/// Why: only so many callers have a place, and one that lost its network never says that it left. A caller that has a
/// heartbeat says something far more often; another one connects again when it has something to say.
const SILENT_LIMIT: Duration = Duration::from_secs(300);
/// The longest wait to connect.
const CONNECT_SECONDS: u64 = 5;

/// Seconds for the whole head of a request for a media file.
const HEAD_SECONDS: u64 = 10;

/// Reads the head of a request, to its empty line, for `within` at most.
///
/// Why: the time limit of the socket is for one read. A caller that sent one byte now and then held its place for hours.
fn head_of(reader: &mut dyn Read, within: Duration) -> Vec<u8> {
    let (mut head, mut byte, started) = (Vec::new(), [0u8; 1], Instant::now());
    while !head.ends_with(b"\r\n\r\n")
        && head.len() < 16 * 1024
        && started.elapsed() < within
        && reader.read(&mut byte).is_ok_and(|count| count == 1)
    {
        head.push(byte[0]);
    }
    head
}
/// The messages a queue holds before it refuses more.
const QUEUE_LIMIT: usize = 1000;
/// How long a read waits before the loop looks at its queue.
const READ_TICK: Duration = Duration::from_millis(50);

/// One end of a socket: TCP with its encoding, or a WebSocket.
enum Transport {
    Tcp {
        stream: TcpStream,
        decoder: Decoder,
        encoding: Encoding,
    },
    WebSocket(Box<tungstenite::WebSocket<TcpStream>>),
}

impl Transport {
    fn tcp(stream: TcpStream) -> Transport {
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(READ_TICK));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(ANSWER_SECONDS)));
        Transport::Tcp {
            stream,
            decoder: Decoder::default(),
            encoding: Encoding::BigEndian,
        }
    }

    fn websocket(socket: tungstenite::WebSocket<TcpStream>) -> Transport {
        let _ = socket.get_ref().set_read_timeout(Some(READ_TICK));
        let _ = socket.get_ref().set_write_timeout(Some(Duration::from_secs(ANSWER_SECONDS)));
        Transport::WebSocket(Box::new(socket))
    }

    /// The messages read in one tick (none when nothing came); an error when the socket closed.
    fn read(&mut self) -> Result<Vec<String>, String> {
        match self {
            Transport::Tcp {
                stream,
                decoder,
                encoding,
            } => {
                let mut bytes = [0u8; 16 * 1024];
                match stream.read(&mut bytes) {
                    Ok(0) => Err("closed".into()),
                    Ok(count) => {
                        let messages = decoder.push(&bytes[..count])?;
                        // the Tap answers in the encoding it was spoken to in
                        if let Some(found) = decoder.encoding() {
                            *encoding = found;
                        }
                        Ok(messages)
                    }
                    Err(read_error)
                        if matches!(
                            read_error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        Ok(Vec::new())
                    }
                    Err(read_error) => Err(read_error.to_string()),
                }
            }
            Transport::WebSocket(socket) => match socket.read() {
                Ok(tungstenite::Message::Text(text)) => Ok(vec![text.as_str().to_string()]),
                Ok(tungstenite::Message::Binary(bytes)) => Decoder::default().push(&bytes),
                Ok(tungstenite::Message::Close(_)) => Err("closed".into()),
                Ok(_) => Ok(Vec::new()),
                Err(tungstenite::Error::Io(io_error))
                    if matches!(
                        io_error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    Ok(Vec::new())
                }
                Err(socket_error) => Err(socket_error.to_string()),
            },
        }
    }

    fn write(&mut self, text: &str) -> Result<(), String> {
        match self {
            Transport::Tcp {
                stream, encoding, ..
            } => stream
                .write_all(&encoding.encode(text))
                .map_err(|write_error| write_error.to_string()),
            Transport::WebSocket(socket) => socket
                .send(tungstenite::Message::text(text.to_string()))
                .map_err(|socket_error| socket_error.to_string()),
        }
    }

    fn is_websocket(&self) -> bool {
        matches!(self, Transport::WebSocket(_))
    }

    fn encoding_name(&self) -> &'static str {
        match self {
            Transport::Tcp { encoding, .. } => encoding.name(),
            Transport::WebSocket(_) => "WebSocket",
        }
    }
}

/// The Tap's messages waiting for one peer and port.
pub struct Queue {
    peer: String,
    port: Port,
    waiting: Mutex<VecDeque<Message>>,
    wake: Condvar,
    /// A passive connection of the peer's carries this queue (the sender thread does not dial meanwhile).
    attached: AtomicBool,
    /// The queue's peer was removed: its thread ends.
    closed: AtomicBool,
    status: Mutex<LinkStatus>,
}

/// What the face shows of a link.
#[derive(Clone, Default)]
struct LinkStatus {
    connected: bool,
    how: String,
    error: String,
    sent: u64,
    answered: u64,
    failed: u64,
    last_answer: f64,
}

impl Queue {
    fn push(&self, message: Message) -> Result<(), String> {
        let mut waiting = lock(&self.waiting);
        if waiting.len() >= QUEUE_LIMIT {
            return Err(format!(
                "{} {}: {QUEUE_LIMIT} messages wait already",
                self.peer,
                self.port.name()
            ));
        }
        waiting.push_back(message);
        self.wake.notify_all();
        Ok(())
    }

    fn pop(&self) -> Option<Message> {
        lock(&self.waiting).pop_front()
    }

    fn put_back(&self, message: Message) {
        lock(&self.waiting).push_front(message);
    }

    fn is_empty(&self) -> bool {
        lock(&self.waiting).is_empty()
    }

    fn set_status(&self, change: impl FnOnce(&mut LinkStatus)) {
        change(&mut lock(&self.status));
    }
}

/// Every queue, by (peer, port).
fn queues() -> &'static Mutex<BTreeMap<(String, Port), Arc<Queue>>> {
    static QUEUES: OnceLock<Mutex<BTreeMap<(String, Port), Arc<Queue>>>> = OnceLock::new();
    QUEUES.get_or_init(Default::default)
}

/// The queue of a peer and port, made (with its thread) the first time.
fn queue(peer: &str, port: Port) -> Arc<Queue> {
    let mut all = lock(queues());
    if let Some(existing) = all.get(&(peer.to_string(), port)) {
        return existing.clone();
    }
    let made = Arc::new(Queue {
        peer: peer.to_string(),
        port,
        waiting: Mutex::new(VecDeque::new()),
        wake: Condvar::new(),
        attached: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        status: Mutex::new(LinkStatus::default()),
    });
    all.insert((peer.to_string(), port), made.clone());
    let worker = made.clone();
    wbs_common::spawn_named(
        &format!(
            "mos-{}-{}",
            port.name(),
            peer.chars().take(8).collect::<String>()
        ),
        move || sender(worker),
    );
    made
}

/// Queues a message for a peer on the port of its kind.
pub fn send(peer: &str, message: Message) -> Result<(), String> {
    if state().peer(peer).is_none() {
        return Err(format!("no peer {peer}"));
    }
    queue(peer, crate::message::port_of(message.kind())).push(message)
}

/// The peers changed: queues of removed peers end; peers with a heartbeat get their queues (and threads) now.
pub fn peers_changed() {
    let peers = state().settings.peers.clone();
    let mut all = lock(queues());
    all.retain(|(name, _), existing| {
        let keep = peers.iter().any(|peer| &peer.name == name);
        if !keep {
            existing.closed.store(true, Ordering::SeqCst);
            existing.wake.notify_all();
        }
        keep
    });
    drop(all);
    for peer in peers
        .iter()
        .filter(|peer| peer.heartbeat_seconds > 0 && !peer.found)
    {
        queue(&peer.name, Port::Lower);
    }
}

/// What the expected answer to a sent message is. Why: the sender waits for it, and takes nothing else for it.
fn answers(sent: &Message, received: &Message) -> bool {
    if let (Some(sent_id), Some(received_id)) = (sent.message_id, received.message_id) {
        if sent_id != received_id {
            return false;
        }
    }
    let kind = received.kind();
    match sent.kind() {
        "heartbeat" => kind == "heartbeat",
        "reqMachInfo" => kind == "listMachInfo",
        "mosReqObj" => matches!(kind, "mosObj" | "mosAck"),
        "roReq" => matches!(kind, "roList" | "roAck"),
        "roReqAll" => kind == "roListAll",
        "mosReqObjList" => kind == "mosObjList",
        "mosReqSearchableSchema" => kind == "mosListSearchableSchema",
        "mosObj" | "mosListAll" | "mosReqAll" | "mosObjCreate" | "mosReqObjAction" => {
            kind == "mosAck"
        }
        _ => kind == "roAck" || kind == "mosAck",
    }
}

/// True for a sent message that waits for an answer.
fn waits(message: &Message) -> bool {
    !is_answer(message.kind()) && message.kind() != "keepAlive"
}

/// What a connection loop is doing with its queue.
struct Pending {
    message: Message,
    since: Instant,
}

/// Runs one connection until it closes: reads and answers what comes, and (with a queue) sends the queue's
/// messages one at a time. Gives back a message that was sent but not answered, for the next connection.
fn run(transport: Transport, origin: Origin, queue: Option<Arc<Queue>>, label: &str) -> Option<Message> {
    run_with_limit(transport, origin, queue, label, SILENT_LIMIT)
}

/// `run`, with the time after which a caller without a queue that says nothing is closed. Why: the test has a short one.
fn run_with_limit(
    mut transport: Transport,
    origin: Origin,
    queue: Option<Arc<Queue>>,
    label: &str,
    silent_limit: Duration,
) -> Option<Message> {
    let mut pending: Option<Pending> = None;
    let mut quiet_since = Instant::now();
    let (heartbeat_seconds, peer_name) = match &queue {
        Some(queue) => (
            state()
                .peer(&queue.peer)
                .map(|peer| peer.heartbeat_seconds)
                .unwrap_or(0),
            queue.peer.clone(),
        ),
        None => (0, label.to_string()),
    };
    if let Some(queue) = &queue {
        queue.set_status(|status| {
            status.connected = true;
            status.how = format!("{label} · {}", transport.encoding_name());
            status.error.clear();
        });
    }
    let close =
        |queue: &Option<Arc<Queue>>, why: &str, pending: Option<Pending>| -> Option<Message> {
            if let Some(queue) = queue {
                queue.set_status(|status| {
                    status.connected = false;
                    status.error = why.to_string();
                });
            }
            pending.map(|pending| pending.message)
        };
    loop {
        if queue
            .as_ref()
            .is_some_and(|queue| queue.closed.load(Ordering::SeqCst))
        {
            return close(&queue, "peer removed", pending);
        }
        // one message at a time: the next only when the last was answered
        if let (Some(queue), None) = (&queue, &pending) {
            if let Some(message) = queue.pop() {
                if let Err(why) = transport.write(&message.to_xml()) {
                    queue.put_back(message);
                    return close(&Some(queue.clone()), &why, None);
                }
                crate::monitor_row("out", &queue.peer, queue.port, &message, "");
                queue.set_status(|status| status.sent += 1);
                quiet_since = Instant::now();
                if waits(&message) {
                    pending = Some(Pending {
                        message,
                        since: Instant::now(),
                    });
                }
            } else if heartbeat_seconds > 0
                && quiet_since.elapsed() >= Duration::from_secs(heartbeat_seconds)
            {
                let _ = handle::send_to(
                    &queue.peer,
                    crate::xml::Element::new("heartbeat")
                        .with_text("time", &crate::message::now_text()),
                );
                quiet_since = Instant::now();
            } else if transport.is_websocket()
                && quiet_since.elapsed() >= Duration::from_secs(KEEP_ALIVE_SECONDS)
            {
                let _ = handle::send_to(&queue.peer, crate::xml::Element::new("keepAlive"));
                quiet_since = Instant::now();
            }
        }
        if let Some(waiting) = &pending {
            if waiting.since.elapsed() >= Duration::from_secs(ANSWER_SECONDS) {
                return close(&queue, "no answer", pending);
            }
        }
        if queue.is_none() && quiet_since.elapsed() >= silent_limit {
            return close(&queue, "silent", pending);
        }
        let texts = match transport.read() {
            Ok(texts) => texts,
            Err(why) => {
                if why == NOT_MOS {
                    state().count("bad");
                    event(format!("{peer_name} {}: {why}", origin.port.name()));
                }
                return close(&queue, &why, pending);
            }
        };
        for text in texts {
            quiet_since = Instant::now();
            let message = match Message::parse(&text) {
                Ok(message) => message,
                Err(why) => {
                    state().count("bad");
                    event(format!(
                        "{peer_name} {}: not a MOS message: {why}",
                        origin.port.name()
                    ));
                    continue;
                }
            };
            if let Some(waiting) = &pending {
                if answers(&waiting.message, &message) {
                    let kind = message.kind().to_string();
                    let refused = (kind == "mosAck" && message.body.text_of("status") == "NACK")
                        || (kind == "roAck"
                            && !matches!(
                                message.body.text_of("roStatus").as_str(),
                                "OK" | "ACK" | ""
                            ));
                    if refused {
                        state().count("nack");
                    }
                    // the answer is taken as any message is (a mosObj, a roList … is kept), but sends nothing back
                    let _ = handle::receive(&origin, &message);
                    if let Some(queue) = &queue {
                        queue.set_status(|status| {
                            status.answered += 1;
                            status.last_answer = wbs_common::now_seconds();
                        });
                    }
                    pending = None;
                    continue;
                }
            }
            for reply in handle::receive(&origin, &message) {
                if let Err(why) = transport.write(&reply.to_xml()) {
                    return close(&queue, &why, pending);
                }
                crate::monitor_row("out", &peer_name, origin.port, &reply, "answer");
            }
        }
    }
}

/// The thread of one queue: connects when there is something to send, runs the connection, tries again.
fn sender(queue: Arc<Queue>) {
    let mut tries: u32 = 0;
    loop {
        if queue.closed.load(Ordering::SeqCst) {
            return;
        }
        let heartbeat = state()
            .peer(&queue.peer)
            .map(|peer| peer.heartbeat_seconds)
            .unwrap_or(0);
        // wait for work (or keep a heartbeat link up), and leave a passive connection to carry the queue
        if (queue.is_empty() && !(heartbeat > 0 && queue.port == Port::Lower))
            || queue.attached.load(Ordering::SeqCst)
        {
            let waiting = lock(&queue.waiting);
            let _ = queue.wake.wait_timeout(waiting, Duration::from_secs(1));
            continue;
        }
        let Some(peer) = state().peer(&queue.peer).cloned() else {
            return;
        };
        let address = format!(
            "{}:{}",
            peer.host,
            if peer.websocket > 0 {
                peer.websocket
            } else {
                peer.port_number(queue.port)
            }
        );
        let connected = connect(&peer, queue.port, &address);
        match connected {
            Ok(transport) => {
                let origin = Origin {
                    port: queue.port,
                    address: peer.host.clone(),
                };
                let label = if transport.is_websocket() {
                    format!("ws {address}")
                } else {
                    format!("tcp {address}")
                };
                if let Some(unanswered) = run(transport, origin, Some(queue.clone()), &label) {
                    tries += 1;
                    if tries >= TRIES {
                        tries = 0;
                        state().count("failed");
                        queue.set_status(|status| status.failed += 1);
                        event(format!(
                            "{} {}: no answer to {} {} after {TRIES} tries",
                            queue.peer,
                            queue.port.name(),
                            unanswered.kind(),
                            unanswered.message_id.unwrap_or(0)
                        ));
                    } else {
                        // sent again with the same messageID (MOS 4.0, 3.1.5)
                        queue.put_back(unanswered);
                    }
                } else {
                    tries = 0;
                }
            }
            Err(why) => {
                queue.set_status(|status| {
                    status.connected = false;
                    status.error = why.clone();
                });
                tries += 1;
                if tries >= TRIES {
                    tries = 0;
                    let dropped = lock(&queue.waiting).drain(..).count();
                    if dropped > 0 {
                        state().count("failed");
                        queue.set_status(|status| status.failed += dropped as u64);
                        event(format!(
                            "{} {}: {why}; {dropped} messages dropped",
                            queue.peer,
                            queue.port.name()
                        ));
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(if tries == 0 { 100 } else { 2000 }));
    }
}

/// Connects to a peer's port: TCP, or its MOS 4.0 WebSocket on the channel of the port.
fn connect(peer: &crate::Peer, port: Port, address: &str) -> Result<Transport, String> {
    let target = address
        .to_socket_addrs()
        .map_err(|resolve_error| format!("{address}: {resolve_error}"))?
        .next()
        .ok_or_else(|| format!("{address}: no address"))?;
    let stream = TcpStream::connect_timeout(&target, Duration::from_secs(CONNECT_SECONDS))
        .map_err(|connect_error| format!("{address}: {connect_error}"))?;
    if peer.websocket == 0 {
        return Ok(Transport::tcp(stream));
    }
    let settings = state().settings.clone();
    let (mos_id, newsroom_id) = peer.envelope(&settings);
    let href = format!(
        "ws://{address}/mos/Communication?mosID={}&ncsID={}&channel={}",
        wbs_sdp::percent_encode(&mos_id),
        wbs_sdp::percent_encode(&newsroom_id),
        port.channel()
    );
    let _ = stream.set_read_timeout(Some(Duration::from_secs(CONNECT_SECONDS)));
    let (socket, _) = tungstenite::client(href.as_str(), stream)
        .map_err(|handshake_error| format!("{href}: {handshake_error}"))?;
    Ok(Transport::websocket(socket))
}

/// The listeners' bindings, by what they serve.
fn bindings() -> &'static Mutex<Vec<(String, Arc<wbs_common::bind::Binding>)>> {
    static BINDINGS: OnceLock<Mutex<Vec<(String, Arc<wbs_common::bind::Binding>)>>> =
        OnceLock::new();
    BINDINGS.get_or_init(Default::default)
}

/// (what, serving) of each listener. Why: the status and the devices list.
pub fn serving() -> Vec<(String, bool)> {
    lock(bindings())
        .iter()
        .map(|(what, binding)| (what.clone(), binding.serving()))
        .collect()
}

/// The links of each peer for the face: each port's state and counts.
pub fn links() -> BTreeMap<String, Value> {
    let mut out: BTreeMap<String, Value> = BTreeMap::new();
    for ((peer, port), queue) in lock(queues()).iter() {
        let status = lock(&queue.status).clone();
        let waiting = lock(&queue.waiting).len();
        let entry = out.entry(peer.clone()).or_insert_with(|| json!({}));
        entry[port.name()] = json!({"connected": status.connected || queue.attached.load(Ordering::SeqCst), "how": status.how, "error": status.error, "sent": status.sent,
                                    "answered": status.answered, "failed": status.failed, "waiting": waiting, "last_answer": status.last_answer, "passive": queue.attached.load(Ordering::SeqCst)});
    }
    out
}

/// Starts the listeners and the queues of the saved peers.
pub fn start() {
    let local = !wbs_common::profile::lan("mos", Some("WBS_MOS_LIVE"));
    let bind_ip = if local { "127.0.0.1" } else { "0.0.0.0" };
    for port in Port::ALL {
        let number = listen_port(port);
        let what = format!("MOS {} :{number}", port.name());
        let binding = wbs_common::bind::keep_bound(
            "MOS",
            &what,
            number,
            local,
            move || TcpListener::bind((bind_ip, number)),
            move |listener| {
                wbs_log::information("MOS", &format!("MOS {} on :{number}", port.name()));
                wbs_common::spawn_named(&format!("mos-listen-{}", port.name()), move || {
                    accept_tcp(listener, port)
                });
            },
        );
        lock(bindings()).push((what, binding));
    }
    let number = websocket_port();
    let what = format!("MOS 4.0 WebSocket :{number}");
    let binding = wbs_common::bind::keep_bound(
        "MOS",
        &what,
        number,
        local,
        move || TcpListener::bind((bind_ip, number)),
        move |listener| {
            wbs_log::information("MOS", &format!("MOS 4.0 WebSocket on :{number}"));
            wbs_common::spawn_named("mos-listen-ws", move || accept_websocket(listener));
        },
    );
    lock(bindings()).push((what, binding));
    peers_changed();
}

/// The address of the caller's socket. Why: `WBS_CONTROL_PEERS` decides by it; the tests give another.
fn caller_of(stream: &TcpStream) -> Option<IpAddr> {
    stream.peer_addr().ok().map(|address| address.ip())
}

fn accept_tcp(listener: TcpListener, port: Port) {
    accept_tcp_callers(listener, port, caller_of);
}

/// `accept_tcp`, with the address of each caller from `address_of`.
fn accept_tcp_callers(listener: TcpListener, port: Port, address_of: fn(&TcpStream) -> Option<IpAddr>) {
    let limit = ConnectionLimit::new("MOS", MAXIMUM_CONNECTIONS);
    for stream in listener.incoming().flatten() {
        // Each MOS message can change a running order or an object, so a caller that may not write gets no connection.
        let caller = address_of(&stream);
        if !wbs_common::guard::control_write_allowed(caller, None) {
            event(format!(
                "{} {}: closed: {}",
                caller.map(|address| address.to_string()).unwrap_or_default(),
                port.name(),
                wbs_common::guard::CONTROL_PEER_REFUSAL
            ));
            continue;
        }
        let address = stream
            .peer_addr()
            .map(|address| address.ip().to_string())
            .unwrap_or_default();
        limit.spawn(&format!("mos-in-{}", port.name()), move || {
            let label = format!("{address} in");
            let _ = run(
                Transport::tcp(stream),
                Origin {
                    port,
                    address: address.clone(),
                },
                None,
                &label,
            );
        });
    }
}

/// The parameters of a MOS 4.0 WebSocket address (mosID, ncsID, channel, passive).
fn query_parameters(uri: &str) -> BTreeMap<String, String> {
    uri.split_once('?')
        .map(|(_, query)| {
            query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .map(|(key, value)| (key.to_string(), wbs_common::percent_decode(value)))
                .collect()
        })
        .unwrap_or_default()
}

/// Tells if the guard lets a request with this Origin and Host through on the port that `stream` was reached at.
///
/// Why (business case audit 2026-12-20, security F2): the MOS WebSocket and the media files answered any Origin and
/// any Host, so a page of another site, or a rebound name (DNS (Domain Name System) rebinding), reached them.
fn guarded(method: &str, origin: Option<&str>, host: Option<&str>, stream: &TcpStream) -> bool {
    let local = stream
        .local_addr()
        .map(|address| address.ip().to_string())
        .unwrap_or_default();
    allowed_at(method, origin, host, &local)
}

/// The guard's rule for a module port reached at the address `local` (wbs_common::guard::check_at).
fn allowed_at(method: &str, origin: Option<&str>, host: Option<&str>, local: &str) -> bool {
    !matches!(
        wbs_common::guard::check_at(method, origin, host, local),
        wbs_common::guard::Verdict::Refuse(_)
    )
}

fn accept_websocket(listener: TcpListener) {
    accept_websocket_callers(listener, caller_of);
}

/// `accept_websocket`, with the address of each caller from `address_of`. The GET of a media file is a read: it stays
/// open to every caller.
fn accept_websocket_callers(listener: TcpListener, address_of: fn(&TcpStream) -> Option<IpAddr>) {
    let limit = ConnectionLimit::new("MOS WebSocket", MAXIMUM_CONNECTIONS);
    for stream in listener.incoming().flatten() {
        let caller = address_of(&stream);
        limit.spawn("mos-in-ws", move || {
            let address = stream
                .peer_addr()
                .map(|address| address.ip().to_string())
                .unwrap_or_default();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(CONNECT_SECONDS)));
            // a plain GET of a media file (profile 6, transfer.rs), not a WebSocket
            let mut first = [0u8; 512];
            let seen = stream.peek(&mut first).unwrap_or(0);
            let request_line = String::from_utf8_lossy(&first[..seen])
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            if let Some(path) = request_line
                .strip_prefix("GET ")
                .and_then(|rest| rest.split_whitespace().next())
                .filter(|path| path.starts_with("/mos/media/"))
            {
                let head = head_of(&mut &stream, Duration::from_secs(HEAD_SECONDS));
                let head_text = String::from_utf8_lossy(&head).to_string();
                let header = |wanted: &str| {
                    head_text.lines().find_map(|line| {
                        line.split_once(':')
                            .filter(|(name, _)| name.trim().eq_ignore_ascii_case(wanted))
                            .map(|(_, value)| value.trim().to_string())
                    })
                };
                let allowed = guarded(
                    "GET",
                    header("Origin").as_deref(),
                    header("Host").as_deref(),
                    &stream,
                );
                crate::transfer::serve(stream, path, allowed);
                return;
            }
            let mut uri = String::new();
            let local = stream
                .local_addr()
                .map(|address| address.ip().to_string())
                .unwrap_or_default();
            let callback =
                |request: &tungstenite::handshake::server::Request,
                 response: tungstenite::handshake::server::Response| {
                    uri = request.uri().to_string();
                    let header = |wanted: &str| {
                        request
                            .headers()
                            .get(wanted)
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_string)
                    };
                    // a page of another site, or a rebound name, may not open a MOS (Media Object Server protocol) channel
                    if !allowed_at(
                        "GET",
                        header("Origin").as_deref(),
                        header("Host").as_deref(),
                        &local,
                    ) {
                        let mut refusal = tungstenite::handshake::server::ErrorResponse::new(Some(
                            "refused".into(),
                        ));
                        *refusal.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
                        return Err(refusal);
                    }
                    // A channel writes: its caller must be allowed by `WBS_CONTROL_PEERS`, or give `WBS_API_TOKEN`.
                    if !wbs_common::guard::control_write_allowed(caller, header("Authorization").as_deref()) {
                        let mut refusal = tungstenite::handshake::server::ErrorResponse::new(Some(
                            wbs_common::guard::CONTROL_PEER_REFUSAL.into(),
                        ));
                        *refusal.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
                        return Err(refusal);
                    }
                    Ok(response)
                };
            let socket = match tungstenite::accept_hdr(stream, callback) {
                Ok(socket) => socket,
                Err(handshake_error) => {
                    wbs_log::warn(
                        "MOS",
                        &format!("WebSocket from {address}: {handshake_error}"),
                    );
                    return;
                }
            };
            let parameters = query_parameters(&uri);
            let port = parameters
                .get("channel")
                .and_then(|channel| Port::from_name(channel))
                .unwrap_or(Port::Lower);
            let passive = parameters
                .get("passive")
                .is_some_and(|value| value.eq_ignore_ascii_case("true"));
            // passive mode: the peer that dialled in gets the Tap's own messages on this socket
            let queue = if passive {
                let settings = state().settings.clone();
                let (mos_id, newsroom_id) = (
                    parameters.get("mosID").cloned().unwrap_or_default(),
                    parameters.get("ncsID").cloned().unwrap_or_default(),
                );
                let (role, identifier) = if mos_id == settings.mos_id {
                    (Role::Ncs, newsroom_id)
                } else {
                    (Role::Mos, mos_id)
                };
                if !settings.passive_allowed(role, &identifier, &address) {
                    wbs_log::warn("MOS", &format!("WebSocket from {address}: passive for {identifier} refused, the peer is set at another address (check_peer_address)"));
                    return;
                }
                let name = handle::peer_name(role, &identifier, &address);
                let carried = queue(&name, port);
                carried.attached.store(true, Ordering::SeqCst);
                Some(carried)
            } else {
                None
            };
            let label = format!("{address} ws{}", if passive { " passive" } else { "" });
            let unanswered = run(
                Transport::websocket(socket),
                Origin {
                    port,
                    address: address.clone(),
                },
                queue.clone(),
                &label,
            );
            if let Some(queue) = queue {
                queue.attached.store(false, Ordering::SeqCst);
                if let Some(message) = unanswered {
                    queue.put_back(message);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A caller that sends a byte now and then loses its place at the end of the time.
    #[test]
    fn a_slow_head_ends_at_its_time() {
        struct Slow;
        impl Read for Slow {
            fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
                std::thread::sleep(Duration::from_millis(5));
                bytes[0] = b'x';
                Ok(1)
            }
        }
        let started = Instant::now();
        assert!(head_of(&mut Slow, Duration::from_millis(100)).len() < 100);
        assert!(started.elapsed() < Duration::from_secs(5));
        let mut whole = &b"GET /mos/media/x HTTP/1.1\r\n\r\nrest"[..];
        assert!(head_of(&mut whole, Duration::from_secs(5)).ends_with(b"1.1\r\n\r\n"));
    }

    #[test]
    fn knows_which_message_answers_which() {
        let message = |kind: &str, identifier: Option<i64>| {
            Message::new("m", "n", identifier, crate::xml::Element::new(kind))
        };
        assert!(answers(
            &message("roCreate", Some(5)),
            &message("roAck", Some(5))
        ));
        assert!(
            !answers(&message("roCreate", Some(5)), &message("roAck", Some(6))),
            "another messageID"
        );
        assert!(answers(
            &message("mosReqObj", Some(1)),
            &message("mosObj", Some(1))
        ));
        assert!(answers(
            &message("reqMachInfo", None),
            &message("listMachInfo", Some(9))
        ));
        assert!(
            !answers(
                &message("roCreate", Some(5)),
                &message("heartbeat", Some(5))
            ),
            "a heartbeat of theirs is not the answer"
        );
        assert!(
            !waits(&message("keepAlive", None))
                && !waits(&message("roAck", Some(1)))
                && waits(&message("heartbeat", Some(1)))
        );
    }

    /// With WBS_CONTROL_PEERS set, a MOS connection (TCP, Transmission Control Protocol, or the 4.0 WebSocket) from an
    /// address that is not listed is closed before a message is read; a listed address is served.
    #[test]
    fn an_unlisted_address_gets_no_connection() {
        wbs_common::guard::set_control_peers(Some("192.0.2.10"));
        let unlisted: fn(&TcpStream) -> Option<IpAddr> = |_| Some("192.0.2.99".parse().unwrap());
        let listed: fn(&TcpStream) -> Option<IpAddr> = |_| Some("192.0.2.10".parse().unwrap());
        for (address_of, served) in [(unlisted, false), (listed, true)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            std::thread::spawn(move || accept_tcp_callers(listener, Port::Upper, address_of));
            let mut stream = TcpStream::connect(address).unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
            let outcome = stream.read(&mut [0u8; 16]);
            let open = matches!(&outcome, Err(read_error) if matches!(read_error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut));
            assert_eq!(open, served, "TCP: {outcome:?}");

            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            std::thread::spawn(move || accept_websocket_callers(listener, address_of));
            let stream = TcpStream::connect(address).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let opened = tungstenite::client(format!("ws://{address}/mos/Communication?channel=ro").as_str(), stream);
            assert_eq!(opened.is_ok(), served, "WebSocket");
        }
        wbs_common::guard::set_control_peers(None);
    }

    /// A caller that says nothing gives its place back, and one that does not read cannot hold a write for ever.
    #[test]
    fn a_silent_caller_is_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut caller = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let transport = Transport::tcp(listener.accept().unwrap().0);
        let Transport::Tcp { stream, .. } = &transport else { panic!("a TCP connection") };
        assert_eq!(stream.write_timeout().unwrap(), Some(Duration::from_secs(ANSWER_SECONDS)));
        let served = std::thread::spawn(move || run_with_limit(transport, Origin { port: Port::Upper, address: "127.0.0.1".into() }, None, "test in", Duration::from_millis(300)));
        caller.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(caller.read(&mut [0u8; 16]).unwrap(), 0, "closed");
        assert!(served.join().unwrap().is_none());
    }

    #[test]
    fn reads_the_websocket_address() {
        let parameters = query_parameters(
            "/mos/Communication?mosID=air%20cache&ncsID=ncs&channel=ro&passive=true",
        );
        assert_eq!(parameters["mosID"], "air cache");
        assert_eq!(Port::from_name(&parameters["channel"]), Some(Port::Upper));
        assert_eq!(parameters["passive"], "true");
    }
}
