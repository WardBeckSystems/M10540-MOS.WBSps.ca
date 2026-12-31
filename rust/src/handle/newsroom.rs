// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Tap as an NCS (Newsroom Computer System): what each message from a MOS (Media Object Server protocol) device
//! does, and the changes of the Tap's own running orders, which go on to the devices that have them.

use super::{answer, common, keep_at_most, object_acknowledge, running_order_acknowledge, send_to, MOST_DESCRIPTIONS};
use crate::message::Message;
use crate::running::RunningOrder;
use crate::xml::Element;
use crate::{event, state, Role};

/// The Tap as an NCS: a message from a MOS device.
pub(super) fn as_newsroom(peer: &str, message: &Message) -> (Vec<Message>, String) {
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
pub(super) fn change_own_order(
    running_order_id: &str,
    change: impl FnOnce(&mut RunningOrder) -> Result<(), String>,
    as_message: impl FnOnce() -> Element,
) -> Result<(), String> {
    let mut current = state();
    let room = current.room_of_own_order(running_order_id);
    let order = current
        .newsroom_orders
        .get_mut(running_order_id)
        .ok_or_else(|| format!("no running order {running_order_id}"))?;
    order.change_within(room, change)?;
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
    let room = current.room_of_own_order(&running_order_id);
    if let Some(order) = current.newsroom_orders.get_mut(&running_order_id) {
        if let Err(why) = order.keep_body(story_id.clone(), send.clone(), room) {
            return Ok(format!("{operation} story {story_id}, its body is not kept: {why}"));
        }
    }
    Ok(format!("{operation} story {story_id}"))
}
