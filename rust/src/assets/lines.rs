// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The lines of the running orders that have a recording or a clip of the Tap, and what a newsroom system asks of them.

use super::holding::{self, Command};
use super::{wrong, Failure};
use crate::running::RunningOrder;
use crate::state;
use crate::xml::Element;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Where a line is: an item of a story of a running order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Place {
    /// The ncsID (the identifier of the NCS (Newsroom Computer System)) whose running order it is. None: one of the Tap's own.
    pub newsroom: Option<String>,
    pub running_order: String,
    pub story: String,
    pub item: String,
}

impl Place {
    /// Reads the place in a request.
    pub(super) fn from_json(fields: &Map<String, Value>) -> Result<Place, Failure> {
        let text = |name: &str| fields.get(name).and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_string);
        let needed = |name: &str| text(name).ok_or_else(|| wrong("a line is named with roID, storyID and itemID, and ncs when a newsroom system sent it"));
        Ok(Place { newsroom: text("ncs"), running_order: needed("roID")?, story: needed("storyID")?, item: needed("itemID")? })
    }

    pub(super) fn to_json(&self) -> Value {
        json!({"ncs": self.newsroom, "roID": self.running_order, "storyID": self.story, "itemID": self.item})
    }
}

/// The first and the last sample that a line plays, both included. None: the whole object.
pub(super) type Part = Option<(u64, u64)>;

/// One line with an object of the Tap.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    pub place: Place,
    /// The objID, which is the identifier of the recording or clip.
    pub object_id: String,
    pub title: String,
    /// What it plays, or why it cannot be played.
    pub part: Result<Part, String>,
    /// Its story has no other item, so a command for the story is one for this line.
    is_alone: bool,
}

impl Line {
    #[cfg(test)]
    pub(super) fn for_test(item: &str) -> Line {
        let place = Place { newsroom: Some("ncs".into()), running_order: "R".into(), story: "S".into(), item: item.into() };
        Line { place, object_id: "one".into(), title: "Clip".into(), part: Ok(None), is_alone: true }
    }

    pub(super) fn to_json(&self, state: &str) -> Value {
        let mut value = self.place.to_json();
        let part = self.part.clone().ok().flatten();
        value["uuid"] = json!(self.object_id);
        value["title"] = json!(self.title);
        value["first_sample"] = json!(part.map(|(first, _)| first));
        value["last_sample"] = json!(part.map(|(_, last)| last));
        value["problem"] = json!(self.part.as_ref().err());
        value["state"] = json!(state);
        value
    }
}

/// Reads a whole number in `element`. None: it is not there.
fn number(element: &Element, name: &str) -> Result<Option<u64>, String> {
    element.optional_text(name).map(|text| text.parse().map_err(|_| format!("{name} is not a number of samples"))).transpose()
}

/// Gives the part of `object` that `item` plays (itemEdStart and itemEdDur, in samples of the object).
fn part_of(item: &Element, object: &Element) -> Result<Part, String> {
    let (rate, length) = (number(object, "objTB")?, number(object, "objDur")?.unwrap_or(0));
    if number(item, "objTB")?.is_some_and(|counted| Some(counted) != rate) {
        return Err("the line counts at another sample rate than the recording".into());
    }
    let (start, duration) = (number(item, "itemEdStart")?, number(item, "itemEdDur")?);
    if start.is_none() && duration.is_none() {
        return Ok(None);
    }
    let first = start.unwrap_or(0);
    let end = duration.map_or(Some(length), |duration| first.checked_add(duration));
    match end {
        Some(end) if first < end && end <= length => Ok(Some((first, end - 1))),
        _ => Err("the line plays a part that the recording does not have".into()),
    }
}

/// The items of one running order, each with its storyID: those of the stories, and those in the text of a story
/// (`<storyItem>` of roStorySend) that the stories do not have.
fn items(order: &RunningOrder) -> Vec<(String, &Element)> {
    let mut found: BTreeMap<(String, String), &Element> = BTreeMap::new();
    let mut places = Vec::new();
    let of_stories = order.stories.iter().flat_map(|story| story.children_named("item").map(|item| (story.text_of("storyID"), item)));
    let of_texts = order.bodies.iter().flat_map(|(story, body)| body.child("storyBody").into_iter().flat_map(|text| text.children_named("storyItem")).map(|item| (story.clone(), item)));
    for (story, item) in of_stories.chain(of_texts) {
        let key = (story.clone(), item.text_of("itemID"));
        if found.insert(key, item).is_none() {
            places.push((story, item));
        }
    }
    places
}

/// Gives the lines of one running order that have an offered object of the Tap.
fn lines_of(newsroom: Option<&str>, order: &RunningOrder, own_mos_id: &str, objects: &BTreeMap<String, &Element>) -> Vec<Line> {
    let items = items(order);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (story, _) in &items {
        *counts.entry(story.clone()).or_default() += 1;
    }
    let ours = items.into_iter().filter(|(_, item)| item.text_of("mosID") == own_mos_id);
    ours.filter_map(|(story, item)| {
        let object_id = item.text_of("objID");
        let object = objects.get(&object_id)?;
        let is_alone = counts.get(&story) == Some(&1);
        Some(Line {
            place: Place { newsroom: newsroom.map(str::to_string), running_order: order.id(), story, item: item.text_of("itemID") },
            title: item.optional_text("itemSlug").unwrap_or_else(|| object.text_of("objSlug")),
            part: part_of(item, object),
            object_id,
            is_alone,
        })
    })
    .collect()
}

/// Gives the lines of the running orders that `is_wanted` takes, by the ncsID (None: the Tap's own) and the roID.
fn of_orders(is_wanted: impl Fn(Option<&str>, &str) -> bool) -> Vec<Line> {
    let current = state();
    let objects: BTreeMap<String, &Element> = current.objects.iter().map(|object| (object.text_of("objID"), object)).filter(|(identifier, _)| current.offers.contains_key(identifier)).collect();
    let received = current.device_orders.iter().map(|((newsroom, identifier), order)| (Some(newsroom.as_str()), identifier, order));
    let own = current.newsroom_orders.iter().map(|(identifier, order)| (None, identifier, order));
    let wanted = received.chain(own).filter(|(newsroom, identifier, _)| is_wanted(*newsroom, identifier));
    wanted.flat_map(|(newsroom, _, order)| lines_of(newsroom, order, &current.settings.mos_id, &objects)).collect()
}

/// Gives every line that has an offered object.
pub(super) fn all() -> Vec<Line> {
    of_orders(|_, _| true)
}

/// Finds the line at `place` as it is now.
pub(super) fn find(place: &Place) -> Result<Line, String> {
    of_orders(|newsroom, identifier| newsroom == place.newsroom.as_deref() && identifier == place.running_order)
        .into_iter()
        .find(|line| line.place == *place)
        .ok_or_else(|| "the rundown has no such line with a recording of the Tap".into())
}

/// Takes roItemCue or roCtrl of a newsroom system. When it is for a line with a recording of the Tap, it is held for a person.
/// None: it is not for such a line. `Err` is what the newsroom system reads in roStatus.
///
/// roItemCue is a notification ("not a command to execute or play", MOS (Media Object Server protocol) 4.0, 3.7.2), so OK
/// is true. roCtrl is a command that was not carried out, so its answer is not OK and says why.
pub(crate) fn asked(key: &(String, String), body: &Element) -> Option<Result<String, String>> {
    let is_notification = body.name == "roItemCue";
    let word = if is_notification { "READY".to_string() } else { body.text_of("command") };
    let command = Command::of_newsroom(&word)?;
    let (story, item) = (body.text_of("storyID"), body.text_of("itemID"));
    let lines: Vec<Line> = of_orders(|newsroom, identifier| newsroom == Some(key.0.as_str()) && identifier == key.1)
        .into_iter()
        .filter(|line| (story.is_empty() || line.place.story == story) && (item.is_empty() || line.place.item == item))
        .collect();
    if lines.is_empty() {
        return None;
    }
    let one = lines.into_iter().next().filter(|line| !story.is_empty() && (!item.is_empty() || line.is_alone));
    let held = one.ok_or_else(|| format!("{word}: name the story and the item")).and_then(|line| {
        line.part.as_ref().map_err(String::clone)?;
        holding::hold(command, &line)
    });
    Some(match (held, is_notification) {
        (Ok(()), false) => Err(format!("held: a person at the Tap confirms {word}")),
        (Ok(()), true) => Ok("cue held for a person".into()),
        (Err(why), true) => Ok(format!("cue not held: {why}")),
        (Err(why), false) => Err(why),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::parse;

    fn part(item: &str) -> Result<Part, String> {
        let object = parse("<mosObj><objTB>48000</objTB><objDur>1000</objDur></mosObj>").unwrap();
        part_of(&parse(&format!("<item>{item}</item>")).unwrap(), &object)
    }

    #[test]
    fn a_line_plays_a_part_that_is_there() {
        assert_eq!(part("<itemEdDur/>"), Ok(None));
        assert_eq!(part("<objTB>48000</objTB><itemEdStart>100</itemEdStart><itemEdDur>200</itemEdDur>"), Ok(Some((100, 299))));
        assert_eq!(part("<itemEdStart>100</itemEdStart>"), Ok(Some((100, 999))));
        assert_eq!(part("<itemEdDur>1000</itemEdDur>"), Ok(Some((0, 999))));
        for wrong in ["<itemEdDur>1001</itemEdDur>", "<itemEdDur>0</itemEdDur>", "<itemEdStart>1000</itemEdStart>", "<itemEdStart>18446744073709551615</itemEdStart><itemEdDur>2</itemEdDur>", "<itemEdStart>one</itemEdStart>", "<objTB>50</objTB>"] {
            assert!(part(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn finds_the_items_of_the_stories_and_of_their_texts() {
        let order = parse("<roCreate><roID>R</roID><story><storyID>A</storyID><item><itemID>1</itemID><objID>one</objID><mosID>tap</mosID></item></story><story><storyID>B</storyID></story></roCreate>").unwrap();
        let mut order = RunningOrder::from_message(&order).unwrap();
        for (story, item) in [("A", "1"), ("B", "2")] {
            let body = format!("<roStorySend><storyBody><p>Words</p><storyItem><itemID>{item}</itemID><objID>one</objID><mosID>tap</mosID></storyItem></storyBody></roStorySend>");
            order.bodies.insert(story.into(), parse(&body).unwrap());
        }
        let object = parse("<mosObj><objID>one</objID><objSlug>Clip</objSlug><objTB>48000</objTB><objDur>9</objDur></mosObj>").unwrap();
        let objects = BTreeMap::from([("one".to_string(), &object)]);
        let lines = lines_of(Some("ncs"), &order, "tap", &objects);
        assert_eq!(lines.iter().map(|line| (line.place.story.as_str(), line.place.item.as_str(), line.is_alone)).collect::<Vec<_>>(), [("A", "1", true), ("B", "2", true)]);
        assert!(lines_of(Some("ncs"), &order, "another", &objects).is_empty(), "the object of another machine");
    }
}
