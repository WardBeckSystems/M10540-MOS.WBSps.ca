// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Tap as a MOS (Media Object Server protocol) device: a message from an NCS (Newsroom Computer System) goes to
//! the one handler of its family. The running order messages are in device/running_orders.rs, the object messages and
//! the Tap's own objects in device/objects.rs.

mod objects;
mod running_orders;

pub(super) use objects::delete_object;
pub(crate) use objects::tell_newsroom_peers;
pub use objects::{create_object, search};

use super::{answer, common, running_order_acknowledge};
use crate::message::Message;
use crate::xml::Element;
use crate::Role;

/// What a handler gives: what goes back on the socket, and what was done (for the monitor).
type Reply = (Vec<Message>, String);

/// One message from an NCS, with what the handlers read of it.
struct DeviceRequest<'message> {
    /// The name of the peer that sent it.
    peer: &'message str,
    message: &'message Message,
    /// The roID of the body, empty when it has none.
    running_order_id: String,
    /// The place of that running order among those the NCSs sent: (ncsID, roID).
    key: (String, String),
}

impl<'message> DeviceRequest<'message> {
    fn new(peer: &'message str, message: &'message Message) -> Self {
        let running_order_id = message.body.text_of("roID");
        let key = (message.newsroom_id.clone(), running_order_id.clone());
        Self {
            peer,
            message,
            running_order_id,
            key,
        }
    }

    fn body(&self) -> &'message Element {
        &self.message.body
    }

    fn kind(&self) -> &'message str {
        self.message.kind()
    }

    /// roAck: "OK" with what was done, or why it was refused.
    fn running_order_answer(&self, result: Result<String, String>) -> Reply {
        let (status, did) = match result {
            Ok(did) => ("OK".to_string(), did),
            Err(why) => (why.clone(), format!("refused: {why}")),
        };
        (
            vec![answer(
                self.message,
                running_order_acknowledge(&self.running_order_id, &status),
            )],
            did,
        )
    }
}

/// The Tap as a MOS device: a message from an NCS.
pub(super) fn as_device(peer: &str, message: &Message) -> Reply {
    if let Some(done) = common(peer, message, Role::Ncs) {
        return done;
    }
    let request = DeviceRequest::new(peer, message);
    match request.kind() {
        "roCreate" | "roReplace" => running_orders::create_or_replace(&request),
        "roDelete" => running_orders::delete(&request),
        "roReq" => running_orders::send_one(&request),
        "roList" => running_orders::keep_listed(&request),
        "roListAll" => running_orders::count_listed(&request),
        "roCtrl" | "roItemCue" => running_orders::control(&request),
        "roStorySend" => running_orders::keep_story_body(&request),
        "roReadyToAir" => running_orders::ready_to_air(&request),
        "mosReqObj" => objects::send_one(&request),
        "mosReqAll" => objects::send_all(&request),
        "mosObjCreate" => objects::create_requested(&request),
        "mosReqObjAction" => objects::act_on_one(&request),
        "mosReqObjList" => objects::list_found(&request),
        "mosReqSearchableSchema" => objects::searchable_schema(&request),
        // roMetadataReplace, roElementAction, the single-purpose story and item messages, and any other kind
        _ => running_orders::change(&request),
    }
}
