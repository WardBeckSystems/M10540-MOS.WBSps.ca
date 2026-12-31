// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A running order (the rundown of a show, "RO" in MOS (Media Object Server protocol)) and every change the
//! protocol makes to it.
//!
//! A running order is its fields (roID, roSlug, roChannel, roEdStart …, its metadata) and its stories in order;
//! a story is its fields and its items in order. Each is kept as the XML (Extensible Markup Language) the NCS
//! (Newsroom Computer System) sent, so that nothing it said is lost when the order is listed back (roList).
//!
//! The changes:
//! - roCreate, roReplace (the whole order), roMetadataReplace (the fields, not the stories), roDelete.
//! - roElementAction (profile 2, MOS 2.8 and 4.0): INSERT, REPLACE, MOVE, DELETE and SWAP of stories, or of items
//!   in a story.
//! - The single-purpose messages that 4.0 never sends but still accepts: roStoryAppend, roStoryInsert,
//!   roStoryReplace, roStoryMove, roStoryMoveMultiple, roStorySwap, roStoryDelete, roItemInsert, roItemReplace,
//!   roItemMoveMultiple, roItemDelete.
//! - mosItemReplace (profile 3: the MOS changes an item it owns), roElementStat (the status of the order, a story or
//!   an item), roStorySend (a story's body, profile 4), roReadyToAir.

use crate::xml::Element;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::received::held_bytes;

/// The most memory that the running orders of one kind (those of newsroom systems, or the Tap's own) hold together, and
/// the most that the story bodies sent to them hold, in bytes. Why: a sender can add stories and bodies without end.
const MOST_BYTES_OF_ORDERS: usize = 128 * 1024 * 1024;
const MOST_BYTES_OF_BODIES: usize = 64 * 1024 * 1024;
/// The most story bodies and the most statuses of one order, and the most characters of the words of a status.
const MOST_BODIES: usize = 4096;
const MOST_STATUSES: usize = 16 * 1024;
const MOST_CHARACTERS: usize = 256;

/// The room that is left for one running order beside the others, in bytes.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub order: usize,
    pub bodies: usize,
}

/// Gives the room for one order beside `others`. Why: the limits are for all orders together.
pub fn room_beside<'order>(others: impl Iterator<Item = &'order RunningOrder>) -> Room {
    let full = Room { order: MOST_BYTES_OF_ORDERS, bodies: MOST_BYTES_OF_BODIES };
    others.fold(full, |room, other| Room {
        order: room.order.saturating_sub(other.held()),
        bodies: room.bodies.saturating_sub(other.body_bytes),
    })
}

/// Gives the first ID of `added` that is in `kept` already, or that comes twice.
///
/// Why a set: each new story was compared with each kept one, which took minutes for a very long message.
fn first_known(kept: &[Element], added: &[Element], identifier_of: fn(&Element) -> String) -> Option<String> {
    let mut known: HashSet<String> = kept.iter().map(identifier_of).collect();
    added.iter().map(identifier_of).find(|identifier| !known.insert(identifier.clone()))
}

/// Gives the first of `identifiers` that no element has.
fn first_missing<'text>(elements: &[Element], identifiers: impl Iterator<Item = &'text str>, identifier_of: fn(&Element) -> String) -> Option<&'text str> {
    let known: HashSet<String> = elements.iter().map(identifier_of).collect();
    let mut identifiers = identifiers;
    identifiers.find(|identifier| !known.contains(*identifier))
}

/// Moves the elements with these IDs, in the order given, before `before` (None, or one that is moved itself: to the end).
fn move_elements(elements: &mut Vec<Element>, identifiers: &[String], before: Option<&str>, identifier_of: fn(&Element) -> String) {
    let wanted: HashSet<&String> = identifiers.iter().collect();
    let (mut moved, mut kept) = (HashMap::new(), Vec::new());
    for element in elements.drain(..) {
        let identifier = identifier_of(&element);
        if wanted.contains(&identifier) {
            moved.insert(identifier, element);
        } else {
            kept.push(element);
        }
    }
    let at = before
        .and_then(|reference| kept.iter().position(|element| identifier_of(element) == reference))
        .unwrap_or(kept.len());
    kept.splice(at..at, identifiers.iter().filter_map(|identifier| moved.remove(identifier)));
    *elements = kept;
}

/// One running order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunningOrder {
    /// Its fields as sent (roID, roSlug, roChannel, roEdStart, roEdDur, roTrigger, macroIn, macroOut,
    /// mosExternalMetadata), in an element named "ro".
    pub head: Element,
    /// Its stories in order, each a <story> with its <item>s.
    pub stories: Vec<Element>,
    /// roReadyToAir's word (READY, NOT READY), if sent.
    pub air: Option<String>,
    /// The status of the order, a story or an item (roElementStat), by "", "story" or "story/item".
    pub statuses: BTreeMap<String, (String, String)>,
    /// The bodies of stories (roStorySend), by storyID.
    pub bodies: BTreeMap<String, Element>,
    /// The memory that the bodies hold, in bytes.
    body_bytes: usize,
    /// When it last changed (seconds since 1970). Why: the face shows what moved.
    pub changed: f64,
}

/// Gives a story's ID.
fn story_id(story: &Element) -> String {
    story.text_of("storyID")
}

/// Gives an item's ID.
fn item_id(item: &Element) -> String {
    item.text_of("itemID")
}

impl RunningOrder {
    /// A running order from roCreate or roReplace (or roList): its fields, then its stories.
    pub fn from_message(body: &Element) -> Result<RunningOrder, String> {
        let mut head = body.clone();
        head.name = "ro".into();
        let stories = head.take_children("story");
        let order = RunningOrder {
            head,
            stories,
            changed: wbs_common::now_seconds(),
            ..Default::default()
        };
        if order.id().is_empty() {
            return Err("no roID".into());
        }
        order.check_unique()?;
        Ok(order)
    }

    /// Its roID.
    pub fn id(&self) -> String {
        self.head.text_of("roID")
    }

    /// Its roSlug.
    pub fn slug(&self) -> String {
        self.head.text_of("roSlug")
    }

    /// Refuses two stories with one ID, or two items with one ID in a story. Why: every change finds them by ID.
    fn check_unique(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for story in &self.stories {
            let identifier = story_id(story);
            if identifier.is_empty() {
                return Err("a story with no storyID".into());
            }
            if !seen.insert(identifier.clone()) {
                return Err(format!("story {identifier} twice"));
            }
            let mut items = std::collections::HashSet::new();
            for item in story.children_named("item") {
                if !items.insert(item_id(item)) {
                    return Err(format!(
                        "item {} twice in story {identifier}",
                        item_id(item)
                    ));
                }
            }
        }
        Ok(())
    }

    /// Replaces the fields (roMetadataReplace), keeping the stories.
    pub fn replace_metadata(&mut self, body: &Element) {
        let mut head = body.clone();
        head.name = "ro".into();
        head.take_children("story");
        self.head = head;
        self.changed = wbs_common::now_seconds();
    }

    /// The order as roList (or as the body of roCreate / roReplace when `name` says so).
    pub fn to_message(&self, name: &str) -> Element {
        let mut body = self.head.clone();
        body.name = name.into();
        for story in &self.stories {
            body.push(story.clone());
        }
        body
    }

    /// The order as roListAll's `<ro>`: the fields only.
    pub fn summary(&self) -> Element {
        self.head.clone()
    }

    fn story_index(&self, identifier: &str) -> Result<usize, String> {
        self.stories
            .iter()
            .position(|story| story_id(story) == identifier)
            .ok_or_else(|| format!("no story {identifier}"))
    }

    fn items_of(&mut self, story: &str) -> Result<(usize, Vec<Element>), String> {
        let index = self.story_index(story)?;
        let items = self.stories[index].take_children("item");
        Ok((index, items))
    }

    /// Puts a story's items back after the change.
    fn put_items(&mut self, index: usize, items: Vec<Element>) {
        for item in items {
            self.stories[index].push(item);
        }
    }

    /// Inserts stories before `before` ("" or None: at the end).
    pub fn insert_stories(
        &mut self,
        before: Option<&str>,
        stories: Vec<Element>,
    ) -> Result<(), String> {
        if let Some(identifier) = first_known(&self.stories, &stories, story_id) {
            return Err(format!("story {identifier} is there already"));
        }
        let at = match before.filter(|identifier| !identifier.is_empty()) {
            Some(identifier) => self.story_index(identifier)?,
            None => self.stories.len(),
        };
        self.stories.splice(at..at, stories);
        self.touched()
    }

    /// Replaces one story with others.
    pub fn replace_story(&mut self, identifier: &str, stories: Vec<Element>) -> Result<(), String> {
        let at = self.story_index(identifier)?;
        self.stories.splice(at..=at, stories);
        self.touched()
    }

    /// Moves stories, in the order given, before `before` ("" or None: to the end).
    pub fn move_stories(
        &mut self,
        identifiers: &[String],
        before: Option<&str>,
    ) -> Result<(), String> {
        // every ID checked first: a refused move changes nothing
        let before = before.filter(|identifier| !identifier.is_empty());
        let named = identifiers.iter().map(String::as_str).chain(before);
        if let Some(identifier) = first_missing(&self.stories, named, story_id) {
            return Err(format!("no story {identifier}"));
        }
        if before
            .is_some_and(|reference| identifiers.iter().any(|identifier| identifier == reference))
        {
            return Err("a story cannot move before itself".into());
        }
        move_elements(&mut self.stories, identifiers, before, story_id);
        self.touched()
    }

    /// Deletes stories.
    pub fn delete_stories(&mut self, identifiers: &[String]) -> Result<(), String> {
        if let Some(identifier) = first_missing(&self.stories, identifiers.iter().map(String::as_str), story_id) {
            return Err(format!("no story {identifier}"));
        }
        let deleted: HashSet<&String> = identifiers.iter().collect();
        self.stories
            .retain(|story| !deleted.contains(&story_id(story)));
        self.touched()
    }

    /// Swaps two stories.
    pub fn swap_stories(&mut self, first: &str, second: &str) -> Result<(), String> {
        let (first_index, second_index) = (self.story_index(first)?, self.story_index(second)?);
        self.stories.swap(first_index, second_index);
        self.touched()
    }

    /// Inserts items into a story before `before` ("" or None: at the end).
    pub fn insert_items(
        &mut self,
        story: &str,
        before: Option<&str>,
        new_items: Vec<Element>,
    ) -> Result<(), String> {
        let (index, mut items) = self.items_of(story)?;
        let result = (|| {
            if let Some(identifier) = first_known(&items, &new_items, item_id) {
                return Err(format!(
                    "item {identifier} is there already in story {story}"
                ));
            }
            let at = match before.filter(|identifier| !identifier.is_empty()) {
                Some(identifier) => items
                    .iter()
                    .position(|item| item_id(item) == identifier)
                    .ok_or_else(|| format!("no item {identifier} in story {story}"))?,
                None => items.len(),
            };
            items.splice(at..at, new_items);
            Ok(())
        })();
        self.put_items(index, items);
        result.and_then(|_| self.touched())
    }

    /// Replaces one item of a story with others.
    pub fn replace_item(
        &mut self,
        story: &str,
        identifier: &str,
        new_items: Vec<Element>,
    ) -> Result<(), String> {
        let (index, mut items) = self.items_of(story)?;
        let result = items
            .iter()
            .position(|item| item_id(item) == identifier)
            .ok_or_else(|| format!("no item {identifier} in story {story}"))
            .map(|at| {
                items.splice(at..=at, new_items);
            });
        self.put_items(index, items);
        result.and_then(|_| self.touched())
    }

    /// Moves items of a story, in the order given, before `before` ("" or None: to the end).
    pub fn move_items(
        &mut self,
        story: &str,
        identifiers: &[String],
        before: Option<&str>,
    ) -> Result<(), String> {
        let (index, mut items) = self.items_of(story)?;
        let before = before.filter(|identifier| !identifier.is_empty());
        let named = identifiers.iter().map(String::as_str).chain(before);
        let result = match first_missing(&items, named, item_id) {
            Some(identifier) => Err(format!("no item {identifier} in story {story}")),
            None => {
                move_elements(&mut items, identifiers, before, item_id);
                Ok(())
            }
        };
        self.put_items(index, items);
        result.and_then(|_| self.touched())
    }

    /// Deletes items of a story.
    pub fn delete_items(&mut self, story: &str, identifiers: &[String]) -> Result<(), String> {
        let (index, mut items) = self.items_of(story)?;
        let missing = first_missing(&items, identifiers.iter().map(String::as_str), item_id);
        if missing.is_none() {
            let deleted: HashSet<&String> = identifiers.iter().collect();
            items.retain(|item| !deleted.contains(&item_id(item)));
        }
        self.put_items(index, items);
        match missing {
            Some(identifier) => Err(format!("no item {identifier} in story {story}")),
            None => self.touched(),
        }
    }

    /// Swaps two items of a story.
    pub fn swap_items(&mut self, story: &str, first: &str, second: &str) -> Result<(), String> {
        let (index, mut items) = self.items_of(story)?;
        let first_index = items.iter().position(|item| item_id(item) == first);
        let second_index = items.iter().position(|item| item_id(item) == second);
        let result = match (first_index, second_index) {
            (Some(first_index), Some(second_index)) => {
                items.swap(first_index, second_index);
                Ok(())
            }
            _ => Err(format!(
                "story {story} has not both items {first} and {second}"
            )),
        };
        self.put_items(index, items);
        result.and_then(|_| self.touched())
    }

    fn touched(&mut self) -> Result<(), String> {
        self.changed = wbs_common::now_seconds();
        Ok(())
    }

    /// Applies roElementAction. Why: profile 2's one message for every change of stories and items.
    pub fn element_action(&mut self, body: &Element) -> Result<(), String> {
        let operation = body
            .attribute("operation")
            .ok_or("roElementAction with no operation")?
            .to_ascii_uppercase();
        let target = body.child("element_target");
        let target_story = target
            .map(|target| target.text_of("storyID"))
            .filter(|text| !text.is_empty());
        let target_item = target
            .map(|target| target.text_of("itemID"))
            .filter(|text| !text.is_empty());
        let source = body
            .child("element_source")
            .ok_or("roElementAction with no element_source")?;
        let stories: Vec<Element> = source.children_named("story").cloned().collect();
        let items: Vec<Element> = source.children_named("item").cloned().collect();
        let story_ids: Vec<String> = source
            .children_named("storyID")
            .map(Element::text)
            .collect();
        let item_ids: Vec<String> = source.children_named("itemID").map(Element::text).collect();
        let need_story = || {
            target_story
                .clone()
                .ok_or_else(|| format!("{operation} of items needs element_target's storyID"))
        };
        match operation.as_str() {
            "INSERT" if !stories.is_empty() => {
                self.insert_stories(target_story.as_deref(), stories)
            }
            "INSERT" if !items.is_empty() => {
                self.insert_items(&need_story()?, target_item.as_deref(), items)
            }
            "REPLACE" if !stories.is_empty() => self.replace_story(
                &target_story.ok_or("REPLACE of a story needs element_target's storyID")?,
                stories,
            ),
            "REPLACE" if !items.is_empty() => {
                let story = need_story()?;
                self.replace_item(
                    &story,
                    &target_item.ok_or("REPLACE of an item needs element_target's itemID")?,
                    items,
                )
            }
            "MOVE" if !story_ids.is_empty() => {
                self.move_stories(&story_ids, target_story.as_deref())
            }
            "MOVE" if !item_ids.is_empty() => {
                self.move_items(&need_story()?, &item_ids, target_item.as_deref())
            }
            "DELETE" if !story_ids.is_empty() => self.delete_stories(&story_ids),
            "DELETE" if !item_ids.is_empty() => self.delete_items(&need_story()?, &item_ids),
            "SWAP" if story_ids.len() == 2 => self.swap_stories(&story_ids[0], &story_ids[1]),
            "SWAP" if item_ids.len() == 2 => {
                self.swap_items(&need_story()?, &item_ids[0], &item_ids[1])
            }
            "SWAP" => Err("SWAP takes exactly two storyIDs or two itemIDs".into()),
            "INSERT" | "REPLACE" | "MOVE" | "DELETE" => {
                Err(format!("{operation}: element_source has nothing it takes"))
            }
            _ => Err(format!("unknown operation {operation}")),
        }
    }

    /// Applies one of the single-purpose story and item messages of MOS 2.8 (4.0 never sends them, but takes them).
    pub fn legacy_action(&mut self, body: &Element) -> Result<(), String> {
        let story_ids: Vec<String> = body.children_named("storyID").map(Element::text).collect();
        let item_ids: Vec<String> = body.children_named("itemID").map(Element::text).collect();
        let stories: Vec<Element> = body.children_named("story").cloned().collect();
        let items: Vec<Element> = body.children_named("item").cloned().collect();
        let first_story = || {
            story_ids
                .first()
                .cloned()
                .ok_or_else(|| format!("{} with no storyID", body.name))
        };
        let first_item = || {
            item_ids
                .first()
                .cloned()
                .ok_or_else(|| format!("{} with no itemID", body.name))
        };
        match body.name.as_str() {
            "roStoryAppend" => self.insert_stories(None, stories),
            "roStoryInsert" => self.insert_stories(Some(&first_story()?), stories),
            "roStoryReplace" => self.replace_story(&first_story()?, stories),
            // the first story goes before the second (none: to the end)
            "roStoryMove" => {
                self.move_stories(&[first_story()?], story_ids.get(1).map(String::as_str))
            }
            "roStorySwap" if story_ids.len() == 2 => {
                self.swap_stories(&story_ids[0], &story_ids[1])
            }
            "roStoryDelete" => self.delete_stories(&story_ids),
            // the last ID is where the others go before (blank: the end)
            "roStoryMoveMultiple" => {
                let (reference, moved) = story_ids
                    .split_last()
                    .ok_or("roStoryMoveMultiple with no storyID")?;
                self.move_stories(moved, Some(reference))
            }
            "roItemInsert" => self.insert_items(&first_story()?, Some(&first_item()?), items),
            "roItemReplace" => self.replace_item(&first_story()?, &first_item()?, items),
            "roItemMoveMultiple" => {
                let (reference, moved) = item_ids
                    .split_last()
                    .ok_or("roItemMoveMultiple with no itemID")?;
                self.move_items(&first_story()?, moved, Some(reference))
            }
            "roItemDelete" => self.delete_items(&first_story()?, &item_ids),
            other => Err(format!("{other}: not a story or item message")),
        }
    }

    /// Applies mosItemReplace: the item of that ID in that story, replaced whole (as the specification says).
    pub fn item_replace(&mut self, story: &str, item: Element) -> Result<(), String> {
        let identifier = item_id(&item);
        self.replace_item(story, &identifier, vec![item])
    }

    /// About the memory that the fields and the stories hold, in bytes.
    fn held(&self) -> usize {
        held_bytes(&self.head) + self.stories.iter().map(held_bytes).sum::<usize>()
    }

    /// Refuses an order that is larger than its room. Why: see MOST_BYTES_OF_ORDERS.
    pub fn check_room(&self, room: Room) -> Result<(), String> {
        if self.held() > room.order {
            return Err("no room for more in the running orders".into());
        }
        Ok(())
    }

    /// Makes a change of the fields or the stories. A change that makes the order larger than its room is taken back.
    pub fn change_within<Done>(&mut self, room: Room, change: impl FnOnce(&mut RunningOrder) -> Result<Done, String>) -> Result<Done, String> {
        let (before, head, stories) = (self.held(), self.head.clone(), self.stories.clone());
        let done = change(self)?;
        if self.held() > before {
            if let Err(why) = self.check_room(room) {
                (self.head, self.stories) = (head, stories);
                return Err(why);
            }
        }
        Ok(done)
    }

    /// Keeps the body of a story (roStorySend), or says why it does not fit.
    pub fn keep_body(&mut self, story: String, body: Element, room: Room) -> Result<(), String> {
        let former = self.bodies.get(&story).map(held_bytes);
        if former.is_none() && self.bodies.len() >= MOST_BODIES {
            return Err(format!("{MOST_BODIES} story bodies are kept already"));
        }
        let bytes = self.body_bytes - former.unwrap_or(0) + held_bytes(&body);
        if bytes > room.bodies {
            return Err("no room for more story bodies".into());
        }
        self.body_bytes = bytes;
        self.bodies.insert(story, body);
        Ok(())
    }

    /// Keeps a status from roElementStat (element `RO`, `STORY` or `ITEM`), when it is one of the first MOST_STATUSES.
    pub fn set_status(&mut self, body: &Element) {
        let key = match (body.optional_text("storyID"), body.optional_text("itemID")) {
            (Some(story), Some(item)) => format!("{story}/{item}"),
            (Some(story), None) => story,
            _ => String::new(),
        };
        let short = |field: &str| body.text_of(field).chars().take(MOST_CHARACTERS).collect::<String>();
        let is_kept = key.len() <= 4 * MOST_CHARACTERS
            && crate::handle::keep_at_most(&mut self.statuses, key, (short("status"), short("time")), MOST_STATUSES);
        if !is_kept {
            return;
        }
        self.changed = wbs_common::now_seconds();
    }

    /// The order for the face: its fields, its stories with their items, the statuses and the bodies sent.
    pub fn to_json(&self) -> Value {
        let stories: Vec<Value> = self
            .stories
            .iter()
            .map(|story| {
                let identifier = story_id(story);
                let items: Vec<Value> = story
                    .children_named("item")
                    .map(|item| {
                        let status = self.statuses.get(&format!("{identifier}/{}", item_id(item)));
                        json!({"itemID": item_id(item), "slug": item.text_of("itemSlug"), "objID": item.text_of("objID"), "mosID": item.text_of("mosID"),
                               "channel": item.text_of("itemChannel"), "duration": item.text_of("itemEdDur"), "status": status.map(|(word, _)| word.clone()), "fields": item.to_json()})
                    })
                    .collect();
                json!({"storyID": identifier, "slug": story.text_of("storySlug"), "number": story.text_of("storyNum"), "items": items,
                       "status": self.statuses.get(&identifier).map(|(word, _)| word.clone()), "body": self.bodies.get(&identifier).map(Element::text)})
            })
            .collect();
        json!({"roID": self.id(), "slug": self.slug(), "channel": self.head.text_of("roChannel"), "start": self.head.text_of("roEdStart"), "duration": self.head.text_of("roEdDur"),
               "air": self.air, "status": self.statuses.get("").map(|(word, _)| word.clone()), "stories": stories, "changed": self.changed, "fields": self.head.to_json()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::parse;

    fn order() -> RunningOrder {
        let text = "<roCreate><roID>RO1</roID><roSlug>SIX</roSlug>\
            <story><storyID>A</storyID><item><itemID>1</itemID><objID>O1</objID><mosID>m</mosID></item><item><itemID>2</itemID><objID>O2</objID><mosID>m</mosID></item><item><itemID>3</itemID><objID>O3</objID><mosID>m</mosID></item></story>\
            <story><storyID>B</storyID></story><story><storyID>C</storyID></story></roCreate>";
        RunningOrder::from_message(&parse(text).unwrap()).unwrap()
    }

    fn stories(order: &RunningOrder) -> String {
        order
            .stories
            .iter()
            .map(story_id)
            .collect::<Vec<_>>()
            .join("")
    }

    fn items(order: &RunningOrder, story: &str) -> String {
        order
            .stories
            .iter()
            .find(|candidate| story_id(candidate) == story)
            .unwrap()
            .children_named("item")
            .map(item_id)
            .collect::<Vec<_>>()
            .join("")
    }

    fn action(order: &mut RunningOrder, text: &str) -> Result<(), String> {
        order.element_action(&parse(text).unwrap())
    }

    #[test]
    fn element_action_on_stories() {
        let mut running = order();
        action(&mut running, "<roElementAction operation=\"INSERT\"><roID>RO1</roID><element_target><storyID>B</storyID></element_target><element_source><story><storyID>X</storyID></story></element_source></roElementAction>").unwrap();
        assert_eq!(stories(&running), "AXBC");
        action(&mut running, "<roElementAction operation=\"MOVE\"><roID>RO1</roID><element_target><storyID>A</storyID></element_target><element_source><storyID>C</storyID><storyID>B</storyID></element_source></roElementAction>").unwrap();
        assert_eq!(stories(&running), "CBAX");
        action(&mut running, "<roElementAction operation=\"SWAP\"><roID>RO1</roID><element_source><storyID>C</storyID><storyID>X</storyID></element_source></roElementAction>").unwrap();
        assert_eq!(stories(&running), "XBAC");
        action(&mut running, "<roElementAction operation=\"REPLACE\"><roID>RO1</roID><element_target><storyID>B</storyID></element_target><element_source><story><storyID>Y</storyID></story></element_source></roElementAction>").unwrap();
        assert_eq!(stories(&running), "XYAC");
        action(&mut running, "<roElementAction operation=\"DELETE\"><roID>RO1</roID><element_source><storyID>X</storyID><storyID>C</storyID></element_source></roElementAction>").unwrap();
        assert_eq!(stories(&running), "YA");
        // an insert with no target goes to the end; a story that is there already is refused
        action(&mut running, "<roElementAction operation=\"INSERT\"><roID>RO1</roID><element_source><story><storyID>Z</storyID></story></element_source></roElementAction>").unwrap();
        assert_eq!(stories(&running), "YAZ");
        assert!(action(&mut running, "<roElementAction operation=\"INSERT\"><roID>RO1</roID><element_source><story><storyID>Z</storyID></story></element_source></roElementAction>").is_err());
        assert!(action(&mut running, "<roElementAction operation=\"DELETE\"><roID>RO1</roID><element_source><storyID>NONE</storyID></element_source></roElementAction>").is_err());
        assert_eq!(stories(&running), "YAZ", "a refused change changes nothing");
    }

    #[test]
    fn element_action_on_items() {
        let mut running = order();
        let target = |item: &str| {
            format!("<element_target><storyID>A</storyID><itemID>{item}</itemID></element_target>")
        };
        action(&mut running, &format!("<roElementAction operation=\"INSERT\"><roID>RO1</roID>{}<element_source><item><itemID>9</itemID><objID>O9</objID><mosID>m</mosID></item></element_source></roElementAction>", target("2"))).unwrap();
        assert_eq!(items(&running, "A"), "1923");
        action(&mut running, &format!("<roElementAction operation=\"MOVE\"><roID>RO1</roID>{}<element_source><itemID>3</itemID></element_source></roElementAction>", target("1"))).unwrap();
        assert_eq!(items(&running, "A"), "3192");
        action(&mut running, "<roElementAction operation=\"SWAP\"><roID>RO1</roID><element_target><storyID>A</storyID></element_target><element_source><itemID>3</itemID><itemID>2</itemID></element_source></roElementAction>").unwrap();
        assert_eq!(items(&running, "A"), "2193");
        action(&mut running, "<roElementAction operation=\"DELETE\"><roID>RO1</roID><element_target><storyID>A</storyID></element_target><element_source><itemID>9</itemID></element_source></roElementAction>").unwrap();
        assert_eq!(items(&running, "A"), "213");
        action(&mut running, &format!("<roElementAction operation=\"REPLACE\"><roID>RO1</roID>{}<element_source><item><itemID>7</itemID><objID>O7</objID><mosID>m</mosID></item></element_source></roElementAction>", target("1"))).unwrap();
        assert_eq!(items(&running, "A"), "273");
        assert!(action(&mut running, "<roElementAction operation=\"MOVE\"><roID>RO1</roID><element_source><itemID>3</itemID></element_source></roElementAction>").is_err(), "items need a story");
        assert_eq!(items(&running, "A"), "273");
    }

    #[test]
    fn the_single_purpose_messages_of_2_8() {
        let mut running = order();
        let legacy = |running: &mut RunningOrder, text: &str| {
            running.legacy_action(&parse(text).unwrap()).unwrap()
        };
        legacy(
            &mut running,
            "<roStoryAppend><roID>RO1</roID><story><storyID>D</storyID></story></roStoryAppend>",
        );
        legacy(&mut running, "<roStoryInsert><roID>RO1</roID><storyID>A</storyID><story><storyID>E</storyID></story></roStoryInsert>");
        assert_eq!(stories(&running), "EABCD");
        legacy(&mut running, "<roStoryMoveMultiple><roID>RO1</roID><storyID>D</storyID><storyID>C</storyID><storyID>E</storyID></roStoryMoveMultiple>");
        assert_eq!(stories(&running), "DCEAB");
        legacy(
            &mut running,
            "<roStoryMove><roID>RO1</roID><storyID>D</storyID><storyID></storyID></roStoryMove>",
        );
        assert_eq!(stories(&running), "CEABD");
        legacy(
            &mut running,
            "<roStorySwap><roID>RO1</roID><storyID>C</storyID><storyID>D</storyID></roStorySwap>",
        );
        legacy(
            &mut running,
            "<roStoryDelete><roID>RO1</roID><storyID>E</storyID></roStoryDelete>",
        );
        assert_eq!(stories(&running), "DABC");
        legacy(&mut running, "<roItemMoveMultiple><roID>RO1</roID><storyID>A</storyID><itemID>3</itemID><itemID>1</itemID></roItemMoveMultiple>");
        assert_eq!(items(&running, "A"), "312");
        legacy(
            &mut running,
            "<roItemDelete><roID>RO1</roID><storyID>A</storyID><itemID>1</itemID></roItemDelete>",
        );
        legacy(&mut running, "<roItemInsert><roID>RO1</roID><storyID>A</storyID><itemID>2</itemID><item><itemID>5</itemID><objID>O</objID><mosID>m</mosID></item></roItemInsert>");
        assert_eq!(items(&running, "A"), "352");
    }

    /// Why: the two replace messages of 2.8 had no test, and a message that names no story or no item must change nothing.
    #[test]
    fn the_replace_messages_of_2_8_and_what_they_refuse() {
        let mut running = order();
        let legacy = |running: &mut RunningOrder, text: &str| running.legacy_action(&parse(text).unwrap());
        legacy(&mut running, "<roStoryReplace><roID>RO1</roID><storyID>B</storyID><story><storyID>X</storyID></story><story><storyID>Y</storyID></story></roStoryReplace>").unwrap();
        assert_eq!(stories(&running), "AXYC", "the story is replaced by the stories of the message, in its place");
        legacy(&mut running, "<roItemReplace><roID>RO1</roID><storyID>A</storyID><itemID>2</itemID><item><itemID>8</itemID><objID>O8</objID><mosID>m</mosID></item><item><itemID>9</itemID><objID>O9</objID><mosID>m</mosID></item></roItemReplace>").unwrap();
        assert_eq!(items(&running, "A"), "1893", "the item is replaced by the items of the message, in its place");
        // refused: a story or an item that is not there, a message with no storyID or itemID, a swap of one story,
        // and a message that is not a story or item message
        for refused in [
            "<roStoryReplace><roID>RO1</roID><storyID>NONE</storyID><story><storyID>Z</storyID></story></roStoryReplace>",
            "<roStoryReplace><roID>RO1</roID><story><storyID>Z</storyID></story></roStoryReplace>",
            "<roItemReplace><roID>RO1</roID><storyID>A</storyID><itemID>NONE</itemID><item><itemID>7</itemID><objID>O7</objID><mosID>m</mosID></item></roItemReplace>",
            "<roItemReplace><roID>RO1</roID><storyID>A</storyID><item><itemID>7</itemID><objID>O7</objID><mosID>m</mosID></item></roItemReplace>",
            "<roItemInsert><roID>RO1</roID><itemID>1</itemID><item><itemID>7</itemID><objID>O7</objID><mosID>m</mosID></item></roItemInsert>",
            "<roStoryMoveMultiple><roID>RO1</roID></roStoryMoveMultiple>",
            "<roItemMoveMultiple><roID>RO1</roID><storyID>A</storyID></roItemMoveMultiple>",
            "<roStorySwap><roID>RO1</roID><storyID>A</storyID></roStorySwap>",
            "<roCreate><roID>RO1</roID></roCreate>",
        ] {
            assert!(legacy(&mut running, refused).is_err(), "{refused}");
        }
        assert_eq!(stories(&running), "AXYC", "a refused message changes no story");
        assert_eq!(items(&running, "A"), "1893", "a refused message changes no item");
    }

    #[test]
    fn lists_back_what_was_sent_and_refuses_duplicates() {
        let running = order();
        let listed = RunningOrder::from_message(&running.to_message("roList")).unwrap();
        assert_eq!(listed.stories, running.stories);
        assert_eq!(listed.head, running.head);
        assert!(RunningOrder::from_message(&parse("<roCreate><roID>R</roID><story><storyID>A</storyID></story><story><storyID>A</storyID></story></roCreate>").unwrap()).is_err());
        assert!(RunningOrder::from_message(
            &parse("<roCreate><roSlug>no ID</roSlug></roCreate>").unwrap()
        )
        .is_err());
    }

    /// A message with very many stories or items is a short work.
    #[test]
    fn a_very_long_message_is_a_short_work() {
        let started = std::time::Instant::now();
        let elements = |name: &str, identifier: &str, first: usize| -> Vec<Element> { (first..first + 30_000).map(|number| Element::new(name).with_text(identifier, &number.to_string())).collect() };
        let mut order = RunningOrder::default();
        order.insert_stories(None, elements("story", "storyID", 0)).unwrap();
        order.insert_stories(Some("0"), elements("story", "storyID", 30_000)).unwrap();
        assert_eq!(story_id(&order.stories[30_000]), "0");
        assert!(order.insert_stories(None, elements("story", "storyID", 1)).is_err());
        order.insert_items("5", None, elements("item", "itemID", 0)).unwrap();
        order.insert_items("5", None, elements("item", "itemID", 30_000)).unwrap();
        let half: Vec<String> = (0..30_000).map(|number| number.to_string()).collect();
        order.move_items("5", &half, None).unwrap();
        order.delete_items("5", &half).unwrap();
        order.move_stories(&half, Some("30000")).unwrap();
        assert_eq!((story_id(&order.stories[0]), story_id(&order.stories[30_000])), ("0".into(), "30000".into()));
        order.delete_stories(&half).unwrap();
        assert_eq!(order.stories.len(), 30_000);
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }

    /// The bodies, the statuses and the stories have a limit, and what is kept can still change or go.
    #[test]
    fn an_order_does_not_grow_without_end() {
        let mut order = order();
        let body = |length: usize| Element::new("roStorySend").with_text("storyBody", &"x".repeat(length));
        let room = |bytes: usize| Room { order: bytes, bodies: bytes };
        order.keep_body("A".into(), body(5_000), room(10_000)).unwrap();
        assert!(order.keep_body("B".into(), body(5_000), room(10_000)).is_err());
        order.keep_body("A".into(), body(6_000), room(10_000)).unwrap();
        assert_eq!(room_beside([&order, &order].into_iter()).bodies, MOST_BYTES_OF_BODIES - 2 * held_bytes(&body(6_000)));
        for number in 0..MOST_BODIES + 5 {
            let _ = order.keep_body(number.to_string(), body(1), room(usize::MAX));
        }
        assert_eq!(order.bodies.len(), MOST_BODIES);
        for number in 0..MOST_STATUSES + 5 {
            order.set_status(&Element::new("roElementStat").with_text("storyID", &number.to_string()).with_text("status", &"P".repeat(9_000)));
        }
        order.set_status(&Element::new("roElementStat").with_text("storyID", &"s".repeat(9_000)));
        assert_eq!((order.statuses.len(), order.statuses["7"].0.len()), (MOST_STATUSES, MOST_CHARACTERS));

        let full = room(order.held());
        let before = order.stories.clone();
        let insert = |order: &mut RunningOrder| order.insert_stories(None, vec![Element::new("story").with_text("storyID", "NEW")]);
        assert!(order.change_within(full, insert).is_err());
        assert_eq!(order.stories, before, "a refused change changes nothing");
        order.change_within(room(0), |order| order.delete_stories(&[story_id(&before[0])])).unwrap();
        order.change_within(room(usize::MAX), insert).unwrap();
    }
}
