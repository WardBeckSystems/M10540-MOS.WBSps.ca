// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Tap talks MOS (Media Object Server protocol) to itself: as an NCS (Newsroom Computer System) it sends its
//! running orders, controls and requests over real sockets to itself as a MOS device, which answers; and back.
//! One test, in order. Why: MOS keeps one state for the process, and the steps build on each other.

use super::*;
use serde_json::json;
use std::time::{Duration, Instant};

/// A free TCP (Transmission Control Protocol) port on this machine.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Waits up to five seconds for `test` to hold.
fn until(what: &str, test: impl Fn() -> bool) {
    let start = Instant::now();
    while !test() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "waited for {what}: {}",
            serde_json::to_string_pretty(&status("")).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn post_json(value: Value) -> Result<Value, String> {
    post(value.as_object().unwrap())
}

#[test]
fn the_tap_as_newsroom_drives_itself_as_a_mos_device() {
    let folder = std::env::temp_dir().join(format!("wbs-mos-test-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (lower, upper, query, websocket) = (free_port(), free_port(), free_port(), free_port());
    std::env::set_var("WBS_MOS_FILE", folder.join("mos.json"));
    std::env::set_var("WBS_MOS_LOWER", lower.to_string());
    std::env::set_var("WBS_MOS_UPPER", upper.to_string());
    std::env::set_var("WBS_MOS_QUERY", query.to_string());
    std::env::set_var("WBS_MOS_WEBSOCKET", websocket.to_string());
    std::env::set_var("WBS_MOS_MEDIA", folder.join("media"));
    std::env::set_var(
        "WBS_MOS_MEDIA_BASE",
        format!("http://127.0.0.1:{websocket}/mos/media/"),
    );
    start();
    until("the listeners", || {
        link::serving().len() == 4 && link::serving().iter().all(|(_, served)| *served)
    });

    post_json(json!({"settings": {"mos_id": "tap.mos", "ncs_id": "tap.ncs"}})).unwrap();
    let ports = json!({"lower": lower, "upper": upper, "query": query});
    let mut device = json!({"name": "self", "host": "127.0.0.1", "role": "mos", "id": "tap.mos", "heartbeat_seconds": 0});
    let mut newsroom = json!({"name": "self-ncs", "host": "127.0.0.1", "role": "ncs", "id": "tap.ncs", "heartbeat_seconds": 0});
    for peer in [&mut device, &mut newsroom] {
        for (key, value) in ports.as_object().unwrap() {
            peer[key] = value.clone();
        }
    }
    post_json(json!({"peer": device})).unwrap();
    post_json(json!({"peer": newsroom})).unwrap();

    // profile 2: a running order made, sent, then changed (the change goes on to the device)
    post_json(json!({"order": {"roID": "RO1", "slug": "SIX", "stories": [{"storyID": "A", "items": [{"itemID": "1", "objID": "O1", "mosID": "tap.mos"}]}], "peer": "self"}})).unwrap();
    let device_order = |stories: usize| {
        state()
            .device_orders
            .get(&("tap.ncs".to_string(), "RO1".to_string()))
            .is_some_and(|order| order.stories.len() == stories)
    };
    until("roCreate on the device", || device_order(1));
    post_json(json!({"order": {"xml": "<roElementAction operation=\"INSERT\"><roID>RO1</roID><element_source><story><storyID>B</storyID></story></element_source></roElementAction>"}})).unwrap();
    until("roElementAction on the device", || device_order(2));

    // a second roCreate of the same order is refused (roAck not OK)
    post_json(json!({"order_send": {"roID": "RO1", "peer": "self", "kind": "create"}})).unwrap();
    until("the NACK", || {
        state().counts.get("nack").copied().unwrap_or(0) >= 1
    });

    // profile 5: control, on the timeline
    post_json(json!({"control": {"peer": "self", "roID": "RO1", "storyID": "A", "itemID": "1", "command": "EXECUTE"}})).unwrap();
    until("roCtrl on the timeline", || {
        timeline("since=0")["marks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|mark| {
                mark["kind"] == "roCtrl" && mark["text"] == "EXECUTE" && mark["dir"] == "in"
            })
    });

    // profile 4: the device tells the NCS an item plays; the NCS keeps the status
    post_json(json!({"status": {"ncs": "self-ncs", "roID": "RO1", "storyID": "A", "itemID": "1", "status": "PLAY"}})).unwrap();
    until("roElementStat on the NCS", || {
        state().newsroom_orders.get("RO1").is_some_and(|order| {
            order
                .statuses
                .get("A/1")
                .is_some_and(|(word, _)| word == "PLAY")
        })
    });

    // profile 1: a new object on the device goes to its NCS
    let made = post_json(
        json!({"object": {"slug": "Opening clip", "type": "VIDEO", "tb": "59.94", "dur": "600"}}),
    )
    .unwrap();
    let object_id = made["objID"].as_str().unwrap().to_string();
    until("mosObj on the NCS", || {
        state()
            .received_objects
            .entries()
            .any(|((mos, identifier), _)| mos == "tap.mos" && identifier == &object_id)
    });

    // profile 3: the search, and an object made at the NCS's request
    post_json(json!({"request": {"peer": "self", "kind": "mosReqObjList", "search": "opening"}}))
        .unwrap();
    until("mosObjList", || {
        state()
            .found
            .as_ref()
            .is_some_and(|found| found.text_of("listReturnTotal") == "1")
    });
    post_json(json!({"request": {"peer": "self", "kind": "mosObjCreate", "slug": "Made by request", "type": "STILL"}})).unwrap();
    until("the made object on the NCS", || {
        state()
            .received_objects
            .entries()
            .any(|(_, object)| object.text_of("objSlug") == "Made by request")
    });

    // profile 0: machine information, both ways
    post_json(json!({"request": {"peer": "self", "kind": "reqMachInfo"}})).unwrap();
    until("listMachInfo", || {
        state()
            .machines
            .get("tap.mos")
            .is_some_and(|machine| machine.text_of("mosRev") == "4.0")
    });

    // profile 1: all objects, as one mosListAll
    state().received_objects.remove_device("tap.mos");
    post_json(json!({"request": {"peer": "self", "kind": "mosReqAll", "pause": "0"}})).unwrap();
    until("mosListAll", || state().received_objects.count() == 2);

    // MOS 4.0: the same over the WebSocket
    post_json(json!({"peer": {"name": "ws", "host": "127.0.0.1", "role": "mos", "id": "tap.mos", "websocket": websocket, "heartbeat_seconds": 0}})).unwrap();
    post_json(json!({"request": {"peer": "ws", "kind": "roReq", "roID": "RO1"}})).unwrap();
    until("roList over the WebSocket", || {
        link::links()
            .get("ws")
            .is_some_and(|links| links["upper"]["answered"] == 1)
    });

    // a request sent again with the same messageID is answered again and not done twice
    let again = Message::new("tap.mos", "tap.ncs", Some(424242), xml::parse("<roElementAction operation=\"INSERT\"><roID>RO1</roID><element_source><story><storyID>C</storyID></story></element_source></roElementAction>").unwrap());
    let origin = handle::Origin {
        port: Port::Upper,
        address: "127.0.0.1".into(),
    };
    let first = handle::receive(&origin, &again);
    let second = handle::receive(&origin, &again);
    assert_eq!(first, second);
    assert_eq!(first[0].body.text_of("roStatus"), "OK");
    assert!(device_order(3), "story C once");

    // profile 6: a file of the Tap's is served on the WebSocket port, and its object says where
    let clip: Vec<u8> = (0..3_000_000u32).map(|index| (index % 251) as u8).collect();
    std::fs::write(transfer::media_folder().join("clip.wav"), &clip).unwrap();
    let made = post_json(
        json!({"object": {"slug": "Clip with a file", "type": "AUDIO", "file": "clip.wav"}}),
    )
    .unwrap();
    assert_eq!(
        made["objPaths"]["objPath"]["#text"],
        format!("http://127.0.0.1:{websocket}/mos/media/clip.wav")
    );
    let scratch = folder.join("fetched.wav");
    assert_eq!(
        transfer::fetch_into(
            &format!("http://127.0.0.1:{websocket}/mos/media/clip.wav"),
            "127.0.0.1",
            &scratch
        )
        .unwrap(),
        transfer::Fetched {
            bytes: clip.len() as u64,
            path: scratch.clone(),
            is_length_checked: true
        }
    );
    assert_eq!(std::fs::read(&scratch).unwrap(), clip);
    assert!(
        transfer::fetch_into(
            &format!("http://127.0.0.1:{websocket}/mos/media/..%2Fmos.json"),
            "127.0.0.1",
            &scratch
        )
        .is_err(),
        "only the media folder"
    );
    // hostile peers (audit 2026-12-20, security F1, F2): no local path, no file://, no machine but the sender
    std::fs::write(folder.join("secret.txt"), "not for peers").unwrap();
    for path in [
        folder.join("secret.txt").display().to_string(),
        format!("file://{}", folder.join("secret.txt").display()),
    ] {
        assert!(
            transfer::fetch_into(&path, "127.0.0.1", &scratch).is_err(),
            "{path} refused"
        );
    }
    assert!(
        transfer::fetch_into(
            &format!("http://127.0.0.1:{websocket}/mos/media/clip.wav"),
            "192.0.2.7",
            &scratch
        )
        .is_err(),
        "a machine that did not send the order"
    );
    let raw_get = |host: &str, extra: &str| {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", websocket)).unwrap();
        std::io::Write::write_all(
            &mut stream,
            format!("GET /mos/media/clip.wav HTTP/1.1\r\nHost: {host}\r\n{extra}\r\n").as_bytes(),
        )
        .unwrap();
        let mut answer = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stream, &mut answer);
        String::from_utf8_lossy(&answer)
            .lines()
            .next()
            .unwrap_or("")
            .to_string()
    };
    assert!(
        raw_get(&format!("127.0.0.1:{websocket}"), "").contains("200"),
        "a program with no Origin gets the file"
    );
    assert!(
        raw_get(
            &format!("127.0.0.1:{websocket}"),
            "Origin: https://evil.example\r\n"
        )
        .contains("403"),
        "a page of another site does not"
    );
    // a rebound name (DNS (Domain Name System) rebinding): no Origin, but a Host that is not this machine
    assert!(
        raw_get("rebound.example", "").contains("403"),
        "a rebound Host gets no file"
    );
    let mut rebound = tungstenite::client::IntoClientRequest::into_client_request(format!(
        "ws://127.0.0.1:{websocket}/mos/Communication?mosID=x&ncsID=y&channel=ro"
    ))
    .unwrap();
    rebound
        .headers_mut()
        .insert("Host", "rebound.example".parse().unwrap());
    assert!(
        tungstenite::connect(rebound).is_err(),
        "a rebound Host opens no MOS channel"
    );
    let mut hostile = tungstenite::client::IntoClientRequest::into_client_request(format!(
        "ws://127.0.0.1:{websocket}/mos/Communication?mosID=x&ncsID=y&channel=ro"
    ))
    .unwrap();
    hostile
        .headers_mut()
        .insert("Origin", "https://evil.example".parse().unwrap());
    assert!(
        tungstenite::connect(hostile).is_err(),
        "a page of another site opens no MOS channel"
    );
    // an order with an item that another machine holds: the Tap copies it and keeps it as its own object
    let far = format!("<roCreate><roID>FAR</roID><roSlug>FAR</roSlug><story><storyID>S</storyID><item><itemID>1</itemID><itemSlug>Far clip</itemSlug><objID>FAR1</objID>\
        <mosID>video.server9.mos</mosID><objPaths><objPath techDescription=\"WAV\">http://127.0.0.1:{websocket}/mos/media/clip.wav</objPath></objPaths></item></story></roCreate>");
    let order = Message::new("tap.mos", "tap.ncs", Some(5150), xml::parse(&far).unwrap());
    assert_eq!(
        handle::receive(&origin, &order)[0].body.text_of("roStatus"),
        "OK"
    );
    until("the copy of FAR1", || {
        state()
            .transfers
            .get("video.server9.mos/FAR1")
            .is_some_and(|copy| copy["state"] == "done")
    });
    assert_eq!(
        std::fs::read(transfer::media_folder().join("video-server9_clip.wav")).unwrap(),
        clip
    );
    let copied = state()
        .objects
        .iter()
        .find(|object| object.text_of("objID") == "FAR1")
        .cloned()
        .unwrap();
    assert_eq!(copied.text_of("objSlug"), "Far clip");
    assert!(copied
        .child("objPaths")
        .unwrap()
        .text()
        .ends_with("/mos/media/video-server9_clip.wav"));
    until("FAR1 told to the newsroom", || {
        state()
            .received_objects
            .entries()
            .any(|((mos, identifier), _)| mos == "tap.mos" && identifier == "FAR1")
    });

    // the state outlives a restart
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(folder.join("mos.json")).unwrap()).unwrap();
    assert_eq!(saved["mos_id"], "tap.mos");
    assert!(saved["next_message_id"].as_i64().unwrap() > 1);
    assert_eq!(saved["peers"].as_array().unwrap().len(), 3);

    // a device whose objects do not fit is answered NACK, and removing its peer frees what it had
    let origin = handle::Origin {
        port: Port::Lower,
        address: "127.0.0.1".into(),
    };
    let told = |message_id: i64, object: Element| {
        let message = Message::new("far.mos", "tap.ncs", Some(message_id), object);
        handle::receive(&origin, &message)[0].body.clone()
    };
    let small = Element::new("mosObj").with_text("objID", "SMALL");
    assert_eq!(told(1, small).text_of("status"), "ACK");
    let mut huge = Element::new("mosObj").with_text("objID", "HUGE");
    for _ in 0..received::MOST_BYTES_OF_A_DEVICE / 64 {
        huge.push(Element::new("a"));
    }
    assert_eq!(told(2, huge.clone()).text_of("status"), "NACK");
    let list = Element::new("mosListAll").with(huge);
    assert_eq!(told(3, list).text_of("status"), "NACK");
    let kept = || {
        state()
            .received_objects
            .entries()
            .filter(|((mos, _), _)| mos == "far.mos")
            .count()
    };
    assert_eq!(kept(), 1);
    post_json(json!({"remove_peer": "far.mos"})).unwrap();
    assert_eq!(kept(), 0);

    // a web page's HTTP (Hypertext Transfer Protocol) request with a MOS message in its body is closed, not done
    let posted = Message::new(
        "tap.mos",
        "tap.ncs",
        Some(9),
        xml::parse("<roCreate><roID>FROM-A-PAGE</roID><roSlug>PAGE</roSlug></roCreate>").unwrap(),
    )
    .to_xml();
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", upper)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let request = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{upper}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{posted}",
        posted.len()
    );
    std::io::Write::write_all(&mut socket, request.as_bytes()).unwrap();
    // closed with nothing answered: the end of the stream, or a reset when bytes were left unread
    let mut answer = Vec::new();
    if let Err(read_error) = std::io::Read::read_to_end(&mut socket, &mut answer) {
        assert_eq!(read_error.kind(), std::io::ErrorKind::ConnectionReset);
    }
    assert!(answer.is_empty());
    assert!(!state()
        .device_orders
        .keys()
        .any(|(_, order)| order == "FROM-A-PAGE"));

    each_device_message_reaches_its_handler();
    an_offer_outlives_a_restart();
    a_device_changes_the_orders_of_the_newsroom();
    let _ = std::fs::remove_dir_all(&folder);
}

/// The device messages that the steps above do not check the answer of, one after the other, each with what its own
/// handler answers or keeps. Why: as_device only chooses the handler, so a wrong or empty arm must be seen here.
fn each_device_message_reaches_its_handler() {
    let origin = handle::Origin {
        port: Port::Upper,
        address: "127.0.0.1".into(),
    };
    // messageIDs of their own, so none is taken for a retry
    let mut message_id = 900_000;
    let mut told = |xml_text: &str| {
        message_id += 1;
        let body = xml::parse(xml_text).unwrap();
        let message = Message::new("tap.mos", "tap.ncs", Some(message_id), body);
        handle::receive(&origin, &message)
            .into_iter()
            .map(|answer| answer.body)
            .collect::<Vec<_>>()
    };
    let key = ("tap.ncs".to_string(), "ARMS".to_string());
    let kept_order = || state().device_orders.get(&key).cloned();

    // roList comes in on its own and is kept; roReq gives it back
    assert!(told("<roList><roID>ARMS</roID><roSlug>ARMS</roSlug><story><storyID>A</storyID></story></roList>").is_empty());
    assert!(kept_order().is_some(), "roList kept");
    let listed = told("<roReq><roID>ARMS</roID></roReq>");
    assert_eq!(listed[0].name, "roList");
    assert_eq!(listed[0].text_of("roID"), "ARMS");

    assert!(
        told("<roListAll><ro><roID>ONE</roID></ro><ro><roID>TWO</roID></ro></roListAll>")
            .is_empty()
    );
    assert!(
        monitor("since=0")["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["did"] == "2 running orders on the NCS"),
        "roListAll counted"
    );

    for command in [
        "<roCtrl><roID>ARMS</roID><storyID>A</storyID><command>EXECUTE</command></roCtrl>",
        "<roItemCue><roID>ARMS</roID><storyID>A</storyID><roEventType>Cue</roEventType></roItemCue>",
    ] {
        assert_eq!(told(command)[0].text_of("roStatus"), "OK", "{command}");
    }

    assert_eq!(
        told("<roStorySend><roID>ARMS</roID><storyID>A</storyID></roStorySend>")[0]
            .text_of("roStatus"),
        "OK"
    );
    assert!(
        kept_order().unwrap().bodies.contains_key("A"),
        "story body kept"
    );

    assert_eq!(
        told("<roReadyToAir><roID>ARMS</roID><roAir>READY</roAir></roReadyToAir>")[0]
            .text_of("roStatus"),
        "OK"
    );
    assert_eq!(kept_order().unwrap().air.as_deref(), Some("READY"));

    assert_eq!(
        told("<roDelete><roID>ARMS</roID></roDelete>")[0].text_of("roStatus"),
        "OK"
    );
    assert!(kept_order().is_none(), "roDelete");

    // all objects go to a peer once at a time, and a very long pause is made short
    assert_eq!(told("<mosReqAll><pause>999999999</pause></mosReqAll>")[0].text_of("status"), "ACK");
    assert_eq!(told("<mosReqAll><pause>999999999</pause></mosReqAll>")[0].text_of("status"), "NACK");

    let unknown = told("<mosReqObj><objID>NONE</objID></mosReqObj>");
    assert_eq!(unknown[0].name, "mosAck");
    assert_eq!(unknown[0].text_of("statusDescription"), "unknown object");

    let acted = told("<mosReqObjAction operation=\"NEW\"><objID>ACTED</objID><objSlug>Acted on</objSlug></mosReqObjAction>");
    assert_eq!(acted[0].text_of("status"), "ACK");
    assert!(state()
        .objects
        .iter()
        .any(|object| object.text_of("objID") == "ACTED"));

    assert_eq!(
        told("<mosReqSearchableSchema/>")[0].name,
        "mosListSearchableSchema"
    );
}

/// Writes the settings file and reads it as a new start of the Tap does.
fn an_offer_outlives_a_restart() {
    let identifier = "019b7212-0000-7000-8000-00000000000a".to_string();
    let object = Element::new("mosObj").with_text("objID", &identifier).with_text("objSlug", "Harbour");
    {
        let mut current = state();
        current.objects.push(object.clone());
        current.offers.insert(identifier.clone(), assets::Offer::Recording);
        current.cue_player = Some(2);
        current.save();
    }
    let started = load();
    assert_eq!(started.offers, BTreeMap::from([(identifier, assets::Offer::Recording)]));
    assert_eq!((started.objects.last(), started.cue_player), (Some(&object), Some(2)));
}

/// The two messages with which a MOS device changes a running order of the newsroom: mosItemReplace (profile 3) and
/// roReqStoryAction (profile 7). Each is judged by its roAck, by the newsroom's order, and by the copy of the device
/// that has the order, which must become the same.
fn a_device_changes_the_orders_of_the_newsroom() {
    let origin = handle::Origin {
        port: Port::Upper,
        address: "127.0.0.1".into(),
    };
    post_json(json!({"order": {"roID": "ASKED", "slug": "ASKED", "peer": "self", "stories": [
        {"storyID": "A", "items": [{"itemID": "1", "objID": "OLD", "mosID": "tap.mos"}, {"itemID": "2", "objID": "KEPT", "mosID": "tap.mos"}]},
        {"storyID": "B", "items": []}]}}))
    .unwrap();
    // "story:item=object,item=object" for each story, in order
    let layout = |order: &crate::running::RunningOrder| {
        order
            .stories
            .iter()
            .map(|story| {
                let items: Vec<String> = story
                    .children_named("item")
                    .map(|item| format!("{}={}", item.text_of("itemID"), item.text_of("objID")))
                    .collect();
                format!(
                    "{}{}:{}",
                    story.text_of("storyID"),
                    story.text_of("storySlug"),
                    items.join(",")
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let on_newsroom = || layout(&state().newsroom_orders["ASKED"]);
    let on_device = || {
        state()
            .device_orders
            .get(&("tap.ncs".to_string(), "ASKED".to_string()))
            .map(layout)
    };
    let both_hold = |wanted: &str, step: &str| {
        assert_eq!(on_newsroom(), wanted, "{step} on the newsroom");
        until(&format!("{step} on the device"), || {
            on_device().as_deref() == Some(wanted)
        });
    };
    both_hold("A:1=OLD,2=KEPT B:", "the order");

    // messageIDs of their own, so none is taken for a retry
    let mut message_id = 910_000;
    let mut status_of = |xml_text: &str| {
        message_id += 1;
        let body = xml::parse(xml_text).unwrap();
        let message = Message::new("tap.mos", "tap.ncs", Some(message_id), body);
        let answers = handle::receive(&origin, &message);
        assert_eq!(answers.len(), 1, "{xml_text}");
        assert_eq!(answers[0].body.name, "roAck", "{xml_text}");
        assert_eq!(answers[0].message_id, Some(message_id));
        answers[0].body.text_of("roStatus")
    };

    // mosItemReplace: the item whole, its neighbour untouched
    assert_eq!(
        status_of("<mosItemReplace><roID>ASKED</roID><storyID>A</storyID><item><itemID>1</itemID><objID>NEW</objID><mosID>tap.mos</mosID></item></mosItemReplace>"),
        "OK"
    );
    both_hold("A:1=NEW,2=KEPT B:", "mosItemReplace");

    let action = |operation: &str, running_order: &str, story: &str, slug: &str| {
        format!("<roReqStoryAction operation=\"{operation}\"><roStorySend><roID>{running_order}</roID><storyID>{story}</storyID>{slug}<storyBody><p>words of {operation}</p></storyBody></roStorySend></roReqStoryAction>")
    };
    // roReqStoryAction: each operation; UPDATE changes the fields of the story and leaves its items
    for (operation, story, slug, wanted) in [
        ("NEW", "C", "", "A:1=NEW,2=KEPT B: C:"),
        (
            "UPDATE",
            "A",
            "<storySlug>-lead</storySlug>",
            "A-lead:1=NEW,2=KEPT B: C:",
        ),
        ("MOVE", "A", "", "B: C: A-lead:1=NEW,2=KEPT"),
        ("DELETE", "B", "", "C: A-lead:1=NEW,2=KEPT"),
    ] {
        assert_eq!(
            status_of(&action(operation, "ASKED", story, slug)),
            "OK",
            "{operation}"
        );
        both_hold(wanted, operation);
    }
    assert!(
        state().newsroom_orders["ASKED"].bodies.contains_key("C"),
        "the body of the new story is kept"
    );

    // what cannot be done is refused with the reason, and changes nothing
    let before = on_newsroom();
    for (message, reason) in [
        (
            "<mosItemReplace><roID>ASKED</roID><storyID>A</storyID></mosItemReplace>".to_string(),
            "no item",
        ),
        (
            "<mosItemReplace><roID>ASKED</roID><storyID>A</storyID><item><itemID>9</itemID></item></mosItemReplace>".to_string(),
            "9",
        ),
        (
            "<mosItemReplace><roID>NONE</roID><storyID>A</storyID><item><itemID>1</itemID></item></mosItemReplace>".to_string(),
            "no running order NONE",
        ),
        (
            "<roReqStoryAction operation=\"NEW\"/>".to_string(),
            "no roStorySend",
        ),
        (action("SHUFFLE", "ASKED", "A", ""), "unknown operation"),
        (action("UPDATE", "ASKED", "Z", ""), "no story Z"),
        (action("NEW", "ASKED", "A", ""), "A"),
        (action("DELETE", "NONE", "A", ""), "no running order NONE"),
    ] {
        let status = status_of(&message);
        assert!(
            status != "OK" && status.contains(reason),
            "{message} gave {status}"
        );
    }
    assert_eq!(on_newsroom(), before, "a refused message changes nothing");
}

#[test]
fn a_caller_cannot_grow_a_kept_map_without_limit() {
    let mut map = std::collections::BTreeMap::new();
    assert!(crate::handle::keep_at_most(&mut map, "first".to_string(), 1, 1));
    assert!(!crate::handle::keep_at_most(&mut map, "second".to_string(), 2, 1));
    assert!(crate::handle::keep_at_most(&mut map, "first".to_string(), 3, 1), "a kept name can change");
    assert_eq!(map.into_iter().collect::<Vec<_>>(), vec![("first".to_string(), 3)]);
}

/// The address check of a passive connection: off as delivered; when on, a peer that was set by hand gets its waiting
/// messages only from its own address, and a peer that was found or is not known is not checked.
#[test]
fn a_passive_connection_of_a_set_peer_comes_from_its_address_when_the_check_is_on() {
    let set = Peer::from_json(&json!({"name": "air", "host": "192.0.2.10", "role": "mos", "id": "air.mos"})).unwrap();
    let mut found = Peer::from_json(&json!({"name": "desk", "host": "192.0.2.20", "role": "ncs", "id": "desk.ncs"})).unwrap();
    found.found = true;
    let mut settings = Settings { mos_id: "tap.mos".into(), newsroom_id: "tap.ncs".into(), peers: vec![set, found], check_peer_address: false };
    assert!(settings.passive_allowed(Role::Mos, "air.mos", "198.51.100.7"), "off as delivered: a peer behind address translation still connects");
    settings.check_peer_address = true;
    assert!(!settings.passive_allowed(Role::Mos, "air.mos", "198.51.100.7"), "another address does not get the messages of a set peer");
    assert!(settings.passive_allowed(Role::Mos, "air.mos", "192.0.2.10"));
    assert!(!settings.passive_allowed(Role::Mos, "air.mos", ""), "no address is no proof");
    assert!(settings.passive_allowed(Role::Ncs, "desk.ncs", "198.51.100.7"), "a found peer has the address it called from");
    assert!(settings.passive_allowed(Role::Mos, "new.mos", "198.51.100.7"), "a peer that is not known becomes a found one");
}
