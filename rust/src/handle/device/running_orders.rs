// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The running order messages that a MOS (Media Object Server protocol) device takes: kept, listed, changed,
//! controlled and put on air, each answered with a roAck or a list.

use super::{DeviceRequest, Reply};
use crate::handle::{answer, running_order_acknowledge, MOST_ORDERS};
use crate::running::{room_beside, Room, RunningOrder};
use crate::xml::Element;
use crate::{event, state};

/// Gives the room of the order `key` beside the other orders of newsroom systems.
fn room_of(current: &crate::State, key: &(String, String)) -> Room {
    room_beside(current.device_orders.iter().filter(|(other, _)| *other != key).map(|(_, order)| order))
}

/// roCreate and roReplace: keeps the whole running order. roCreate of an order that is there already is refused.
pub(super) fn create_or_replace(request: &DeviceRequest) -> Reply {
    let DeviceRequest {
        key,
        running_order_id,
        ..
    } = request;
    let result = RunningOrder::from_message(request.body()).and_then(|order| {
        let mut current = state();
        if request.kind() == "roCreate" && current.device_orders.contains_key(key) {
            return Err(format!("running order {running_order_id} is there already"));
        }
        if !current.device_orders.contains_key(key) && current.device_orders.len() >= MOST_ORDERS {
            return Err(format!(
                "{MOST_ORDERS} running orders are kept already: delete one first"
            ));
        }
        order.check_room(room_of(&current, key))?;
        let did = format!("{} stories", order.stories.len());
        current.device_orders.insert(key.clone(), order);
        current.save();
        Ok(did)
    });
    if result.is_ok() {
        follow_order(key, request.peer);
    }
    request.running_order_answer(result)
}

/// roDelete.
pub(super) fn delete(request: &DeviceRequest) -> Reply {
    let mut current = state();
    let removed = current.device_orders.remove(&request.key).is_some();
    if removed {
        current.save();
    }
    drop(current);
    request.running_order_answer(if removed {
        Ok("deleted".into())
    } else {
        Err(format!("no running order {}", request.running_order_id))
    })
}

/// roReq: the running order as roList, or why not.
pub(super) fn send_one(request: &DeviceRequest) -> Reply {
    let running_order_id = &request.running_order_id;
    let current = state();
    let found = current
        .device_orders
        .get(&request.key)
        .or_else(|| current.newsroom_orders.get(running_order_id))
        .map(|order| order.to_message("roList"));
    drop(current);
    match found {
        Some(list) => (vec![answer(request.message, list)], "listed".into()),
        None => (
            vec![answer(
                request.message,
                running_order_acknowledge(
                    running_order_id,
                    &format!("no running order {running_order_id}"),
                ),
            )],
            "no such order".into(),
        ),
    }
}

/// roList: the answer to the Tap's roReq, come in on its own: kept as the order.
pub(super) fn keep_listed(request: &DeviceRequest) -> Reply {
    let result = RunningOrder::from_message(request.body()).map(|order| {
        let mut current = state();
        if !current.device_orders.contains_key(&request.key)
            && current.device_orders.len() >= MOST_ORDERS
        {
            return format!("{MOST_ORDERS} running orders are kept already: not kept");
        }
        if let Err(why) = order.check_room(room_of(&current, &request.key)) {
            return why;
        }
        current.device_orders.insert(request.key.clone(), order);
        current.save();
        "kept".to_string()
    });
    (Vec::new(), result.unwrap_or_else(|why| why))
}

/// roListAll: only counted.
pub(super) fn count_listed(request: &DeviceRequest) -> Reply {
    (
        Vec::new(),
        format!(
            "{} running orders on the NCS",
            request.body().children_named("ro").count()
        ),
    )
}

/// roCtrl and roItemCue: the command on the timeline, when the order is there. For a line with a recording of the Tap it is held
/// until a person confirms it (assets/).
pub(super) fn control(request: &DeviceRequest) -> Reply {
    let body = request.body();
    let running_order_id = &request.running_order_id;
    let exists = state().device_orders.contains_key(&request.key);
    let what = if request.kind() == "roCtrl" {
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
    let asked = exists.then(|| crate::assets::asked(&request.key, body)).flatten();
    request.running_order_answer(if let Some(asked) = asked {
        asked
    } else if exists {
        Ok(format!("{what} {place}"))
    } else {
        Err(format!("no running order {running_order_id}"))
    })
}

/// roStorySend: keeps the body of one story with its running order.
pub(super) fn keep_story_body(request: &DeviceRequest) -> Reply {
    let body = request.body();
    let mut current = state();
    let room = room_of(&current, &request.key);
    let result = match current.device_orders.get_mut(&request.key) {
        Some(order) => order
            .keep_body(body.text_of("storyID"), body.clone(), room)
            .map(|_| format!("story {} body", body.text_of("storyID"))),
        None => Err(format!("no running order {}", request.running_order_id)),
    };
    drop(current);
    request.running_order_answer(result)
}

/// roReadyToAir: the air flag of the order.
pub(super) fn ready_to_air(request: &DeviceRequest) -> Reply {
    let body = request.body();
    let mut current = state();
    let result = match current.device_orders.get_mut(&request.key) {
        Some(order) => {
            order.air = Some(body.text_of("roAir"));
            Ok(format!("air {}", body.text_of("roAir")))
        }
        None => Err(format!("no running order {}", request.running_order_id)),
    };
    drop(current);
    request.running_order_answer(result)
}

/// roMetadataReplace, roElementAction and the single-purpose story and item messages: a change of a kept order. Any
/// other kind that came this far is refused here.
pub(super) fn change(request: &DeviceRequest) -> Reply {
    let body = request.body();
    let kind = request.kind();
    let mut current = state();
    let room = room_of(&current, &request.key);
    let result = match current.device_orders.get_mut(&request.key) {
        Some(order) => order.change_within(room, |order| match kind {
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
        }),
        None if kind.starts_with("ro") => {
            Err(format!("no running order {}", request.running_order_id))
        }
        None => Err(format!("{kind}: not a message a MOS device takes")),
    };
    if result.is_ok() {
        current.save();
    }
    drop(current);
    if result.is_ok() {
        follow_order(&request.key, request.peer);
    }
    if kind.starts_with("ro") {
        request.running_order_answer(result)
    } else {
        (Vec::new(), result.unwrap_or_else(|why| why))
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
