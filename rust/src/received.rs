// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The objects that MOS (Media Object Server protocol) devices told the Tap of, kept within limits.
//!
//! Why limits: the mosID and the objID are words of the sender, so a sender that makes new ones without end must not
//! take the memory (security audit 2026-12-24, M5). Each device has a limit and all devices together have one, both
//! of a number of objects and of the memory they hold. An object that does not fit is refused; the objects kept
//! already stay, and a newer copy of one of them is taken when it fits.

use crate::xml::{Content, Element};
use std::collections::BTreeMap;

/// The most objects kept from one device.
pub const MOST_OBJECTS_OF_A_DEVICE: usize = 4096;
/// The most objects kept from all devices together.
pub const MOST_OBJECTS: usize = 16 * 1024;
/// The most memory the objects of one device hold, in bytes.
pub const MOST_BYTES_OF_A_DEVICE: usize = 16 * 1024 * 1024;
/// The most memory the objects of all devices together hold, in bytes.
pub const MOST_BYTES: usize = 64 * 1024 * 1024;

/// What is kept: a number of objects and the bytes they hold.
#[derive(Clone, Copy, Default)]
struct Usage {
    objects: usize,
    bytes: usize,
}

/// The objects, by (mosID, objID).
#[derive(Default)]
pub struct ReceivedObjects {
    objects: BTreeMap<(String, String), Element>,
    devices: BTreeMap<String, Usage>,
    total: Usage,
}

/// About the memory an element takes. Why not the length of its text: many tiny elements take far more memory than
/// their text is long.
pub(crate) fn held_bytes(element: &Element) -> usize {
    let attributes: usize = element
        .attributes
        .iter()
        .map(|(name, value)| std::mem::size_of::<(String, String)>() + name.len() + value.len())
        .sum();
    let children: usize = element
        .children
        .iter()
        .map(|content| match content {
            Content::Element(child) => held_bytes(child),
            Content::Text(text) => std::mem::size_of::<Content>() + text.len(),
        })
        .sum();
    std::mem::size_of::<Content>() + element.name.len() + attributes + children
}

/// The bytes one entry holds: its key and its object.
fn entry_bytes(key: &(String, String), object: &Element) -> usize {
    key.0.len() + key.1.len() + held_bytes(object)
}

impl ReceivedObjects {
    /// Keeps the object a device told of, or says why it does not fit.
    pub fn insert(&mut self, mos_id: &str, object: &Element) -> Result<(), String> {
        let key = (mos_id.to_string(), object.text_of("objID"));
        let former = self.objects.get(&key).map(|kept| entry_bytes(&key, kept));
        let bytes = entry_bytes(&key, object);
        let device = self.devices.get(mos_id).copied().unwrap_or_default();
        // the usage with this object in the place of its former copy
        let with_it = |usage: Usage| Usage {
            objects: usage.objects + usize::from(former.is_none()),
            bytes: usage.bytes - former.unwrap_or(0) + bytes,
        };
        let (device, total) = (with_it(device), with_it(self.total));
        if device.objects > MOST_OBJECTS_OF_A_DEVICE || device.bytes > MOST_BYTES_OF_A_DEVICE {
            return Err("no room for more objects of this device".into());
        }
        if total.objects > MOST_OBJECTS || total.bytes > MOST_BYTES {
            return Err("no room for more objects".into());
        }
        self.devices.insert(key.0.clone(), device);
        self.total = total;
        self.objects.insert(key, object.clone());
        Ok(())
    }

    /// Drops every object of one device and frees its room.
    pub fn remove_device(&mut self, mos_id: &str) {
        if let Some(usage) = self.devices.remove(mos_id) {
            self.total.objects -= usage.objects;
            self.total.bytes -= usage.bytes;
            self.objects.retain(|(device, _), _| device != mos_id);
        }
    }

    /// Gives the objects in the order of their keys.
    pub fn entries(&self) -> impl Iterator<Item = (&(String, String), &Element)> {
        self.objects.iter()
    }

    /// Gives the number of objects kept.
    pub fn count(&self) -> usize {
        self.objects.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(object_id: &str, description: &str) -> Element {
        Element::new("mosObj")
            .with_text("objID", object_id)
            .with_text("description", description)
    }

    #[test]
    fn one_device_is_limited_in_number_and_keeps_taking_newer_copies() {
        let mut received = ReceivedObjects::default();
        for number in 0..MOST_OBJECTS_OF_A_DEVICE {
            received
                .insert("a", &object(&number.to_string(), ""))
                .unwrap();
        }
        assert!(received.insert("a", &object("new", "")).is_err());
        received.insert("a", &object("0", "newer")).unwrap();
        received.insert("b", &object("new", "")).unwrap();
        assert_eq!(received.count(), MOST_OBJECTS_OF_A_DEVICE + 1);
    }

    #[test]
    fn all_devices_together_are_limited_in_number_and_removing_one_frees_room() {
        let mut received = ReceivedObjects::default();
        for number in 0..MOST_OBJECTS {
            let device = (number / MOST_OBJECTS_OF_A_DEVICE).to_string();
            received
                .insert(&device, &object(&number.to_string(), ""))
                .unwrap();
        }
        assert!(received.insert("another", &object("new", "")).is_err());
        received.remove_device("0");
        assert_eq!(received.count(), MOST_OBJECTS - MOST_OBJECTS_OF_A_DEVICE);
        received.insert("another", &object("new", "")).unwrap();
    }

    #[test]
    fn large_objects_are_limited_by_their_bytes() {
        let large = "x".repeat(MOST_BYTES_OF_A_DEVICE / 2);
        let mut received = ReceivedObjects::default();
        received.insert("0", &object("first", &large)).unwrap();
        assert!(received.insert("0", &object("second", &large)).is_err());
        // a newer copy that is too large leaves the kept one as it is
        received.insert("0", &object("small", "")).unwrap();
        assert!(received.insert("0", &object("small", &large)).is_err());
        assert_eq!(received.count(), 2);
        let mut refused = false;
        for device in 1..16 {
            refused |= received
                .insert(&device.to_string(), &object("first", &large))
                .is_err();
        }
        assert!(refused && received.total.bytes <= MOST_BYTES);
    }
}
