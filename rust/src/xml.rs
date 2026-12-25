// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The XML (Extensible Markup Language) of MOS (Media Object Server protocol) messages: a reader into a tree of
//! elements and a writer back.
//!
//! Why its own: a MOS message is well formed XML that need not be valid (no document type is read), and the
//! protocol keeps what it does not know (`mosPayload` and `mosAbstract` hold any XML, an unknown tag is kept and
//! passed on). A tree that keeps every element, its attributes and its text in order does both, with no crate.
//!
//! The reader takes elements, attributes (in single or double quotes), text, the five named entities and numbered
//! character references, CDATA (Character Data) sections, comments, processing instructions and a document type
//! line (the last three are skipped). It refuses what is not well formed: a closing tag that does not match, an
//! unclosed element, nesting deeper than DEPTH_LIMIT.

use serde_json::{json, Map, Value};

/// The deepest nesting read. Why: a message from the network must not run the reader out of stack.
pub const DEPTH_LIMIT: usize = 64;

/// One piece of an element's content.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Element(Element),
    Text(String),
}

/// An element: its name, its attributes in order, and its content in order.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Content>,
}

impl Element {
    /// An element with no attribute and no content.
    pub fn new(name: &str) -> Self {
        Element {
            name: name.to_string(),
            ..Default::default()
        }
    }

    /// An element that holds only `text`.
    pub fn text_element(name: &str, text: &str) -> Self {
        let mut element = Element::new(name);
        if !text.is_empty() {
            element.children.push(Content::Text(text.to_string()));
        }
        element
    }

    /// Adds a child element and gives self back. Why: messages are built as one expression.
    pub fn with(mut self, child: Element) -> Self {
        self.children.push(Content::Element(child));
        self
    }

    /// Adds a child that holds only `text`.
    pub fn with_text(self, name: &str, text: &str) -> Self {
        self.with(Element::text_element(name, text))
    }

    /// Adds a child that holds `text`, only when there is some. Why: optional fields are left out, not sent empty.
    pub fn with_optional(self, name: &str, text: Option<&str>) -> Self {
        match text {
            Some(text) if !text.is_empty() => self.with_text(name, text),
            _ => self,
        }
    }

    /// Adds an attribute.
    pub fn with_attribute(mut self, name: &str, value: &str) -> Self {
        self.attributes.push((name.to_string(), value.to_string()));
        self
    }

    /// Adds a child element in place.
    pub fn push(&mut self, child: Element) {
        self.children.push(Content::Element(child));
    }

    /// Gives the child elements, in order.
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|content| match content {
            Content::Element(element) => Some(element),
            Content::Text(_) => None,
        })
    }

    /// Gives the first child element of this name.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.elements().find(|element| element.name == name)
    }

    /// Gives every child element of this name.
    pub fn children_named<'element>(
        &'element self,
        name: &'element str,
    ) -> impl Iterator<Item = &'element Element> + 'element {
        self.elements().filter(move |element| element.name == name)
    }

    /// Gives the text of the first child of this name, trimmed ("" when there is none).
    pub fn text_of(&self, name: &str) -> String {
        self.child(name).map(Element::text).unwrap_or_default()
    }

    /// Gives the text of the first child of this name, trimmed, or None when that child is missing or empty.
    pub fn optional_text(&self, name: &str) -> Option<String> {
        self.child(name)
            .map(Element::text)
            .filter(|text| !text.is_empty())
    }

    /// Gives all the text inside this element (its own and its descendants'), trimmed.
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.collect_text(&mut out);
        out.trim().to_string()
    }

    fn collect_text(&self, out: &mut String) {
        for content in &self.children {
            match content {
                Content::Text(text) => out.push_str(text),
                Content::Element(element) => element.collect_text(out),
            }
        }
    }

    /// Gives an attribute's value.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Replaces the text of the first child of this name, or adds that child.
    pub fn set_text(&mut self, name: &str, text: &str) {
        for content in &mut self.children {
            if let Content::Element(element) = content {
                if element.name == name {
                    *element = Element::text_element(name, text);
                    return;
                }
            }
        }
        self.push(Element::text_element(name, text));
    }

    /// Takes out every child element of this name and gives them. Why: a running order keeps its stories apart from
    /// the rest of its fields.
    pub fn take_children(&mut self, name: &str) -> Vec<Element> {
        let mut taken = Vec::new();
        self.children.retain(|content| match content {
            Content::Element(element) if element.name == name => {
                taken.push(element.clone());
                false
            }
            _ => true,
        });
        taken
    }

    /// Writes the element as XML text.
    pub fn to_xml(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0, true);
        out
    }

    /// Writes the element with line breaks and tabs between elements (the specification invites them, for reading).
    pub fn to_pretty_xml(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0, false);
        out
    }

    fn write(&self, out: &mut String, depth: usize, compact: bool) {
        out.push('<');
        out.push_str(&self.name);
        for (name, value) in &self.attributes {
            out.push(' ');
            out.push_str(name);
            out.push_str("=\"");
            out.push_str(&escape(value, true));
            out.push('"');
        }
        if self.children.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        // only an element with no text of its own is indented: in mixed content the white space would be text
        let indent = !compact
            && self
                .children
                .iter()
                .all(|content| matches!(content, Content::Element(_)));
        for content in &self.children {
            match content {
                Content::Text(text) => out.push_str(&escape(text, false)),
                Content::Element(element) => {
                    if indent {
                        out.push('\n');
                        out.push_str(&"\t".repeat(depth + 1));
                    }
                    element.write(out, depth + 1, compact);
                }
            }
        }
        if indent {
            out.push('\n');
            out.push_str(&"\t".repeat(depth));
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
    }

    /// Gives the element as JSON (JavaScript Object Notation) for the face: an element with only text is its
    /// text; else an object of its children (a name seen twice becomes a list) and its attributes under "@".
    pub fn to_json(&self) -> Value {
        let elements: Vec<&Element> = self.elements().collect();
        if elements.is_empty() && self.attributes.is_empty() {
            return Value::String(self.text());
        }
        let mut object = Map::new();
        if !self.attributes.is_empty() {
            object.insert(
                "@".into(),
                Value::Object(
                    self.attributes
                        .iter()
                        .map(|(key, value)| (key.clone(), json!(value)))
                        .collect(),
                ),
            );
        }
        let own_text: String = self
            .children
            .iter()
            .filter_map(|content| {
                if let Content::Text(text) = content {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect::<String>()
            .trim()
            .to_string();
        if !own_text.is_empty() {
            object.insert("#text".into(), json!(own_text));
        }
        for element in elements {
            let value = element.to_json();
            match object.get_mut(&element.name) {
                Some(Value::Array(list)) => list.push(value),
                Some(existing) => {
                    let first = existing.take();
                    *existing = Value::Array(vec![first, value]);
                }
                None => {
                    object.insert(element.name.clone(), value);
                }
            }
        }
        Value::Object(object)
    }
}

/// Escapes text for XML: & < > always, and the quote in an attribute.
pub fn escape(text: &str, attribute: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            _ => out.push(character),
        }
    }
    out
}

/// Reads the root element of an XML document. Why: each MOS message is one document.
pub fn parse(text: &str) -> Result<Element, String> {
    let mut reader = Reader {
        characters: text.chars().collect(),
        position: 0,
    };
    reader.skip_prolog()?;
    let root = reader.element(0)?;
    reader.skip_miscellaneous()?;
    if reader.position < reader.characters.len() {
        return Err(format!(
            "text after the root element at character {}",
            reader.position
        ));
    }
    Ok(root)
}

struct Reader {
    characters: Vec<char>,
    position: usize,
}

impl Reader {
    fn peek(&self) -> Option<char> {
        self.characters.get(self.position).copied()
    }

    fn starts_with(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(offset, character)| {
            self.characters.get(self.position + offset) == Some(&character)
        })
    }

    fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.position += 1;
        }
    }

    /// Moves past `end`; an error when it never comes.
    fn skip_past(&mut self, end: &str, what: &str) -> Result<(), String> {
        while self.position < self.characters.len() {
            if self.starts_with(end) {
                self.position += end.chars().count();
                return Ok(());
            }
            self.position += 1;
        }
        Err(format!("{what} not closed"))
    }

    /// Skips a byte order mark, the XML declaration, comments, processing instructions and a document type line.
    fn skip_prolog(&mut self) -> Result<(), String> {
        if self.peek() == Some('\u{feff}') {
            self.position += 1;
        }
        self.skip_miscellaneous()?;
        if self.starts_with("<!DOCTYPE") {
            let mut depth = 0usize;
            while let Some(character) = self.peek() {
                self.position += 1;
                match character {
                    '[' => depth += 1,
                    ']' => depth = depth.saturating_sub(1),
                    '>' if depth == 0 => break,
                    _ => {}
                }
            }
            self.skip_miscellaneous()?;
        }
        Ok(())
    }

    fn skip_miscellaneous(&mut self) -> Result<(), String> {
        loop {
            self.skip_whitespace();
            if self.starts_with("<?") {
                self.skip_past("?>", "a processing instruction")?;
            } else if self.starts_with("<!--") {
                self.skip_past("-->", "a comment")?;
            } else {
                return Ok(());
            }
        }
    }

    fn name(&mut self) -> Result<String, String> {
        let start = self.position;
        while self.peek().is_some_and(|character| {
            !character.is_whitespace() && !matches!(character, '>' | '/' | '=' | '<' | '"' | '\'')
        }) {
            self.position += 1;
        }
        if start == self.position {
            return Err(format!("a name expected at character {start}"));
        }
        Ok(self.characters[start..self.position].iter().collect())
    }

    fn element(&mut self, depth: usize) -> Result<Element, String> {
        if depth > DEPTH_LIMIT {
            return Err(format!("nested deeper than {DEPTH_LIMIT}"));
        }
        if self.peek() != Some('<') {
            return Err(format!(
                "an element expected at character {}",
                self.position
            ));
        }
        self.position += 1;
        let mut element = Element::new(&self.name()?);
        loop {
            self.skip_whitespace();
            match self.peek() {
                Some('/') if self.starts_with("/>") => {
                    self.position += 2;
                    return Ok(element);
                }
                Some('>') => {
                    self.position += 1;
                    break;
                }
                Some(_) => {
                    let attribute_name = self.name()?;
                    self.skip_whitespace();
                    if self.peek() != Some('=') {
                        return Err(format!("attribute {attribute_name} has no value"));
                    }
                    self.position += 1;
                    self.skip_whitespace();
                    let quote = self
                        .peek()
                        .filter(|character| *character == '"' || *character == '\'')
                        .ok_or_else(|| format!("attribute {attribute_name}: a quote expected"))?;
                    self.position += 1;
                    let start = self.position;
                    while self.peek().is_some_and(|character| character != quote) {
                        self.position += 1;
                    }
                    if self.peek().is_none() {
                        return Err(format!("attribute {attribute_name} not closed"));
                    }
                    let raw: String = self.characters[start..self.position].iter().collect();
                    self.position += 1;
                    element.attributes.push((attribute_name, unescape(&raw)));
                }
                None => return Err(format!("<{}> not closed", element.name)),
            }
        }
        let mut text = String::new();
        loop {
            if self.position >= self.characters.len() {
                return Err(format!("<{}> not closed", element.name));
            }
            if self.starts_with("</") {
                flush(&mut element, &mut text);
                self.position += 2;
                let closing = self.name()?;
                self.skip_whitespace();
                if self.peek() != Some('>') {
                    return Err(format!("</{closing}: > expected"));
                }
                self.position += 1;
                if closing != element.name {
                    return Err(format!("</{closing}> closes <{}>", element.name));
                }
                return Ok(element);
            } else if self.starts_with("<![CDATA[") {
                self.position += 9;
                let start = self.position;
                self.skip_past("]]>", "a CDATA section")?;
                text.extend(&self.characters[start..self.position - 3]);
            } else if self.starts_with("<!--") {
                self.skip_past("-->", "a comment")?;
            } else if self.starts_with("<?") {
                self.skip_past("?>", "a processing instruction")?;
            } else if self.peek() == Some('<') {
                flush(&mut element, &mut text);
                let child = self.element(depth + 1)?;
                element.children.push(Content::Element(child));
            } else {
                let start = self.position;
                while self.peek().is_some_and(|character| character != '<') {
                    self.position += 1;
                }
                let raw: String = self.characters[start..self.position].iter().collect();
                text.push_str(&unescape(&raw));
            }
        }
    }
}

/// Puts gathered text into the element as one piece; whitespace alone between elements is dropped.
fn flush(element: &mut Element, text: &mut String) {
    if !text.trim().is_empty() {
        element.children.push(Content::Text(std::mem::take(text)));
    }
    text.clear();
}

/// Replaces the named entities and character references. An unknown entity is kept as written.
pub fn unescape(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // only as far as the longest reference: a search to the end of the text for each "&" is quadratic
        let Some(end) = rest.bytes().take(13).position(|byte| byte == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let replaced = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match replaced {
            Some(character) => {
                out.push(character);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_a_message_with_attributes_entities_and_cdata() {
        let text = "<?xml version=\"1.0\"?>\n<!-- a note -->\n<mos>\n\t<mosID>air &amp; cache</mosID>\n\t<roElementAction operation='INSERT'><x a=\"1 &lt; 2\"/>\
                    <![CDATA[<raw>]]> &#65;&#x42;</roElementAction>\n</mos>";
        let root = parse(text).unwrap();
        assert_eq!(root.text_of("mosID"), "air & cache");
        let action = root.child("roElementAction").unwrap();
        assert_eq!(action.attribute("operation"), Some("INSERT"));
        assert_eq!(action.child("x").unwrap().attribute("a"), Some("1 < 2"));
        assert_eq!(action.text(), "<raw> AB");
        // what is written reads back the same
        assert_eq!(parse(&root.to_xml()).unwrap(), root);
        assert_eq!(parse(&root.to_pretty_xml()).unwrap(), root);
    }

    #[test]
    fn refuses_what_is_not_well_formed() {
        assert!(parse("<mos><a></b></mos>").is_err());
        assert!(parse("<mos><a>").is_err());
        assert!(parse("<mos></mos><mos></mos>").is_err());
        assert!(parse("<mos a=1></mos>").is_err());
        let deep = format!(
            "{}{}",
            "<a>".repeat(DEPTH_LIMIT + 2),
            "</a>".repeat(DEPTH_LIMIT + 2)
        );
        assert!(parse(&deep).is_err());
    }

    #[test]
    fn keeps_many_ampersands_that_name_nothing() {
        let ampersands = "&".repeat(4_000_000);
        assert_eq!(unescape(&ampersands), ampersands);
    }

    #[test]
    fn gives_json_with_repeated_names_as_lists() {
        let root = parse("<ro><roID>1</roID><story><storyID>A</storyID></story><story><storyID>B</storyID></story></ro>").unwrap();
        let value = root.to_json();
        assert_eq!(value["roID"], "1");
        assert_eq!(value["story"][1]["storyID"], "B");
    }
}
