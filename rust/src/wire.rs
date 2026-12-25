// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The bytes of MOS (Media Object Server protocol) on a socket: the text encoding and where one message ends.
//!
//! - The encoding: the specification's is UCS-2 (the two-byte Universal Character Set), high byte first ("big endian").
//!   Some devices send UTF-8 (Unicode Transformation Format, 8 bit) or the low byte first instead. The first bytes
//!   of a connection tell which (a message starts with "<"), and the replies go back in the same encoding.
//!   Characters past the first 65 536 travel as two units (UTF-16), which a UCS-2 reader shows as two unknowns.
//! - The end of a message: a socket carries one message after another with nothing between them. A message is
//!   the text from "<mos" to its matching "</mos>"; text between messages (white space, an XML (Extensible Markup
//!   Language) declaration) is dropped. A message longer than MESSAGE_LIMIT closes the connection.
//! - The start of a connection: the first character that is not the byte order mark or white space must be "<".
//!   Anything else closes the connection. Why: a web page can send an HTTP (Hypertext Transfer Protocol) request to
//!   these ports, and "text between messages is dropped" would drop its head and take the MOS message in its body.
//! - The cost: each character is read once, however the sender cuts the bytes. Why: a search that starts again at
//!   the head of the message on every read lets a sender of small pieces take a whole processor core.

/// The longest message read, in characters. Why: a sender that never closes </mos> must not take the memory.
pub const MESSAGE_LIMIT: usize = 8 * 1024 * 1024;

/// Why a connection that does not start with "<" is closed.
pub const NOT_MOS: &str = "the connection does not start with \"<\"";

/// A connection's text encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// The specification's: two bytes a character, the high one first.
    BigEndian,
    /// Two bytes a character, the low one first.
    LittleEndian,
    /// UTF-8.
    Utf8,
}

impl Encoding {
    /// The name the face shows.
    pub fn name(self) -> &'static str {
        match self {
            Encoding::BigEndian => "UCS-2 BE",
            Encoding::LittleEndian => "UCS-2 LE",
            Encoding::Utf8 => "UTF-8",
        }
    }

    /// Gives the bytes of `text` in this encoding.
    pub fn encode(self, text: &str) -> Vec<u8> {
        match self {
            Encoding::Utf8 => text.as_bytes().to_vec(),
            Encoding::BigEndian => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
            Encoding::LittleEndian => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        }
    }

    /// Guesses the encoding from the first bytes of a connection, or None until there are two.
    pub fn sniff(bytes: &[u8]) -> Option<Encoding> {
        match bytes {
            [0xFE, 0xFF, ..] | [0x00, _, ..] => Some(Encoding::BigEndian),
            [0xFF, 0xFE, ..] | [_, 0x00, ..] => Some(Encoding::LittleEndian),
            [_, _, ..] => Some(Encoding::Utf8),
            _ => None,
        }
    }
}

/// Splits the bytes of one connection into whole messages.
#[derive(Default)]
pub struct Decoder {
    encoding: Option<Encoding>,
    bytes: Vec<u8>,
    text: String,
    /// The first character came and was "<".
    started: bool,
    /// How far the message that is not yet whole has been read.
    scan: Scan,
}

/// Where the reading of one message stands. It goes on from here when more text comes.
#[derive(Default)]
struct Scan {
    /// The "<mos" that opens the message came: the message starts the text that is left.
    inside: bool,
    /// The bytes of the message already read.
    position: usize,
    /// The elements open at that place.
    depth: usize,
    part: Part,
}

/// The piece of XML (Extensible Markup Language) that the reading is in.
#[derive(Clone, Copy, Default)]
enum Part {
    /// Between two pieces of markup.
    #[default]
    Content,
    /// CDATA (Character Data).
    CharacterData,
    Comment,
    Instruction,
    ClosingTag,
    /// An opening tag, with the mark that opened the quoted attribute value the reading is in.
    Tag(Option<char>),
}

impl Decoder {
    /// A decoder that knows the encoding already (a WebSocket's text frames are UTF-8).
    pub fn with_encoding(encoding: Encoding) -> Self {
        Decoder {
            encoding: Some(encoding),
            ..Default::default()
        }
    }

    /// The encoding found, once the first bytes came.
    pub fn encoding(&self) -> Option<Encoding> {
        self.encoding
    }

    /// Takes bytes from the socket and gives the messages that are now whole (their text, "<mos" … "</mos>").
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, String> {
        self.bytes.extend_from_slice(bytes);
        if self.encoding.is_none() {
            self.encoding = Encoding::sniff(&self.bytes);
        }
        let Some(encoding) = self.encoding else {
            return Ok(Vec::new());
        };
        match encoding {
            Encoding::Utf8 => {
                // keep the bytes of a character cut in two for the next read
                let valid = match std::str::from_utf8(&self.bytes) {
                    Ok(_) => self.bytes.len(),
                    Err(utf8_error) if utf8_error.error_len().is_none() => utf8_error.valid_up_to(),
                    Err(_) => self.bytes.len(),
                };
                let rest = self.bytes.split_off(valid);
                // byte order marks are left out
                self.text
                    .extend(String::from_utf8_lossy(&self.bytes).split('\u{feff}'));
                self.bytes = rest;
            }
            Encoding::BigEndian | Encoding::LittleEndian => {
                let whole = self.bytes.len() / 2 * 2;
                let rest = self.bytes.split_off(whole);
                let units: Vec<u16> = self
                    .bytes
                    .chunks_exact(2)
                    .map(|pair| {
                        if encoding == Encoding::BigEndian {
                            u16::from_be_bytes([pair[0], pair[1]])
                        } else {
                            u16::from_le_bytes([pair[0], pair[1]])
                        }
                    })
                    .collect();
                self.text
                    .extend(String::from_utf16_lossy(&units).split('\u{feff}'));
                self.bytes = rest;
            }
        }
        if !self.started {
            match self.text.trim_start().chars().next() {
                Some('<') => self.started = true,
                Some(_) => return Err(NOT_MOS.to_string()),
                None => {
                    self.text.clear();
                    return Ok(Vec::new());
                }
            }
        }
        let mut messages = Vec::new();
        let mut consumed = 0;
        while let Some(message) = self.next_message(&mut consumed) {
            messages.push(message);
        }
        // once for each read: taking each short message off the front by itself would move the rest every time
        self.text.drain(..consumed);
        if self.text.len() > MESSAGE_LIMIT {
            return Err(format!("a message longer than {MESSAGE_LIMIT} characters"));
        }
        Ok(messages)
    }

    /// Gives the next whole message after `consumed` bytes of the text, and counts in `consumed` what it used:
    /// the message and what was dropped before its "<mos".
    fn next_message(&mut self, consumed: &mut usize) -> Option<String> {
        if !self.scan.inside {
            match find_root_start(&self.text[*consumed..]) {
                Ok(start) => {
                    *consumed += start;
                    self.scan.inside = true;
                }
                Err(dropped) => {
                    *consumed += dropped;
                    return None;
                }
            }
        }
        let end = self.scan.find_root_end(&self.text[*consumed..])?;
        let message = self.text[*consumed..*consumed + end].to_string();
        *consumed += end;
        self.scan = Scan::default();
        Some(message)
    }
}

/// Gives where the first "<mos" that opens the root element starts ("<mos>" or "<mos " …, not "<mosID>"). When
/// there is none yet, the error is how much of the text can be dropped: all but an end that may still become one.
fn find_root_start(text: &str) -> Result<usize, usize> {
    const ROOT: &str = "<mos";
    let mut from = 0;
    while let Some(found) = text[from..].find(ROOT) {
        let at = from + found;
        match text[at + ROOT.len()..].chars().next() {
            Some('>') | Some('/') => return Ok(at),
            Some(character) if character.is_whitespace() => return Ok(at),
            Some(_) => from = at + ROOT.len(),
            None => return Err(at),
        }
    }
    let partial = (1..ROOT.len())
        .rev()
        .find(|length| text.ends_with(&ROOT[..*length]))
        .unwrap_or(0);
    Err(text.len() - partial)
}

impl Scan {
    /// Gives the end (just past "</mos>") of the message that starts the text, skipping CDATA (Character Data) and
    /// comments, or None while it is not all here. The next call goes on where this one stopped, so the text must
    /// be the same message with more at its end.
    fn find_root_end(&mut self, text: &str) -> Option<usize> {
        loop {
            match self.part {
                Part::Content => {
                    let Some(found) = text[self.position..].find('<') else {
                        self.position = text.len();
                        return None;
                    };
                    self.position += found;
                    let rest = &text[self.position..];
                    self.part = if rest.starts_with("<![CDATA[") {
                        Part::CharacterData
                    } else if rest.starts_with("<!--") {
                        Part::Comment
                    } else if rest.starts_with("<?") {
                        Part::Instruction
                    } else if rest.starts_with("</") {
                        Part::ClosingTag
                    } else if "<![CDATA[".starts_with(rest) || "<!--".starts_with(rest) {
                        // too little of it is here to say what it is
                        return None;
                    } else {
                        Part::Tag(None)
                    };
                }
                Part::CharacterData => {
                    self.skip_past(text, "]]>")?;
                }
                Part::Comment => {
                    self.skip_past(text, "-->")?;
                }
                Part::Instruction => {
                    self.skip_past(text, "?>")?;
                }
                Part::ClosingTag => {
                    self.skip_past(text, ">")?;
                    self.depth = self.depth.saturating_sub(1);
                    if self.depth == 0 {
                        return Some(self.position);
                    }
                }
                Part::Tag(mut quote) => {
                    let Some(close) = tag_end(&text[self.position..], &mut quote) else {
                        self.position = text.len();
                        self.part = Part::Tag(quote);
                        return None;
                    };
                    let close = self.position + close;
                    let self_closing = text[..close].ends_with('/');
                    self.position = close + 1;
                    self.part = Part::Content;
                    if !self_closing {
                        self.depth += 1;
                    } else if self.depth == 0 {
                        return Some(self.position);
                    }
                }
            }
        }
    }

    /// Moves past `end` and back to the content, or gives None while `end` is not all here.
    fn skip_past(&mut self, text: &str, end: &str) -> Option<()> {
        let Some(found) = text[self.position..].find(end) else {
            // the last bytes may be the head of `end`: they are searched again
            let mut again = text.len().saturating_sub(end.len() - 1);
            while !text.is_char_boundary(again) {
                again -= 1;
            }
            self.position = self.position.max(again);
            return None;
        };
        self.position += found + end.len();
        self.part = Part::Content;
        Some(())
    }
}

/// Gives the place of the ">" that ends a tag, past any ">" inside quoted attributes. `quote` carries the open
/// quotation mark from one piece of the tag to the next.
fn tag_end(rest: &str, quote: &mut Option<char>) -> Option<usize> {
    for (offset, character) in rest.char_indices() {
        match (*quote, character) {
            (None, '"') | (None, '\'') => *quote = Some(character),
            (Some(open), _) if character == open => *quote = None,
            (None, '>') => return Some(offset),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_big_endian_messages_cut_anywhere() {
        let two = "<mos><mosID>a</mosID><heartbeat><time>t</time></heartbeat></mos>\r\n<mos><x a=\"></mos>\"/><![CDATA[</mos>]]></mos>";
        let bytes = Encoding::BigEndian.encode(two);
        // fed one byte at a time: a character and a message cut at every place
        let mut decoder = Decoder::default();
        let mut messages = Vec::new();
        for byte in &bytes {
            messages.extend(decoder.push(std::slice::from_ref(byte)).unwrap());
        }
        assert_eq!(decoder.encoding(), Some(Encoding::BigEndian));
        assert_eq!(messages.len(), 2);
        assert!(messages[0].starts_with("<mos><mosID>") && messages[0].ends_with("</mos>"));
        assert!(messages[1].ends_with("]]></mos>"));
    }

    #[test]
    fn knows_utf8_and_little_endian_and_a_byte_order_mark() {
        for encoding in [Encoding::Utf8, Encoding::LittleEndian] {
            let mut decoder = Decoder::default();
            let messages = decoder.push(&encoding.encode("<mos><é/></mos>")).unwrap();
            assert_eq!((decoder.encoding(), messages.len()), (Some(encoding), 1));
        }
        let mut with_mark = vec![0xFE, 0xFF];
        with_mark.extend(Encoding::BigEndian.encode("<mos/>"));
        assert_eq!(
            Decoder::default().push(&with_mark).unwrap(),
            vec!["<mos/>".to_string()]
        );
    }

    #[test]
    fn refuses_a_connection_that_does_not_start_with_a_tag() {
        // what a web page can send: an HTTP request with the message in its body
        let request =
            "POST / HTTP/1.1\r\nHost: 127.0.0.1:10541\r\nContent-Type: text/plain\r\n\r\n<mos/>";
        assert_eq!(
            Decoder::default().push(request.as_bytes()),
            Err(NOT_MOS.to_string())
        );
        // the same cut anywhere: refused at the first character, before the message comes
        let mut decoder = Decoder::default();
        assert!(decoder.push(b"P").unwrap().is_empty());
        assert!(decoder.push(b"O").is_err());
    }

    #[test]
    fn takes_a_byte_order_mark_and_white_space_before_the_first_tag() {
        for encoding in [Encoding::Utf8, Encoding::BigEndian, Encoding::LittleEndian] {
            let bytes =
                encoding.encode("\u{feff} \r\n\t<?xml version=\"1.0\"?>\r\n<mos/>\r\n<mos/>");
            let mut decoder = Decoder::default();
            let mut messages = Vec::new();
            for byte in &bytes {
                messages.extend(decoder.push(std::slice::from_ref(byte)).unwrap());
            }
            assert_eq!(messages, vec!["<mos/>".to_string(); 2], "{encoding:?}");
        }
    }

    #[test]
    fn gives_the_same_messages_however_the_bytes_are_cut() {
        let messages = [
            "<mos><a x='>' y=\"'/>\"><!-- </mos> --><? </mos> ?><![CDATA[é]]</mos>é]]></a ></mos>",
            "<mos a=\"</mos>\"><!-- é -- </mos> é--><!d></d></mos>",
            "<mos\t/>",
        ];
        let stream = format!("<x/><mo <mosID> {}", messages.join(" junk <mo "));
        for size in 1..=stream.len() {
            let mut decoder = Decoder::with_encoding(Encoding::Utf8);
            let mut found = Vec::new();
            for piece in stream.as_bytes().chunks(size) {
                found.extend(decoder.push(piece).unwrap());
            }
            assert_eq!(found, messages, "pieces of {size} bytes");
        }
    }

    #[test]
    fn drops_junk_between_messages_and_keeps_none_of_it() {
        let mut decoder = Decoder::with_encoding(Encoding::Utf8);
        let junk = format!("<other/>{}", "junk <other/> ".repeat(1000));
        assert!(decoder.push(junk.as_bytes()).unwrap().is_empty());
        assert!(decoder.text.is_empty());
        assert!(decoder.push(b"junk <mo").unwrap().is_empty());
        assert_eq!(decoder.text, "<mo");
        assert_eq!(decoder.push(b"s/>").unwrap(), vec!["<mos/>".to_string()]);
    }

    #[test]
    fn reads_a_dripped_unterminated_message_once() {
        // a search that started again at the head on every piece would need minutes for each of these
        for opening in [
            "<mos>",
            "<mos><![CDATA[",
            "<mos><!--",
            "<mos><?",
            "<mos a=\"",
        ] {
            let mut decoder = Decoder::with_encoding(Encoding::Utf8);
            assert!(decoder.push(opening.as_bytes()).unwrap().is_empty());
            for _ in 0..1_000_000 {
                assert!(decoder.push(b"x").unwrap().is_empty());
            }
            assert!(decoder.scan.position + 3 > decoder.text.len(), "{opening}");
        }
    }

    #[test]
    fn does_not_take_mos_id_for_the_root() {
        let mut decoder = Decoder::with_encoding(Encoding::Utf8);
        assert!(decoder.push(b"<mosID>x</mosID>").unwrap().is_empty());
        assert_eq!(
            decoder.push(b"<mos><mosID>x</mosID></mos>").unwrap().len(),
            1
        );
    }
}
