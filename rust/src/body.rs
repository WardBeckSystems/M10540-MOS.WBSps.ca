// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The body of an HTTP (HyperText Transfer Protocol) answer, and whether all of it came
//! (WardBeckSystems/WBSps.ca-Site-building-tools#144).
//!
//! Why: a connection that drops looks like the end of the file. So the end of the connection is the end of the body only
//! when the answer announced no length. Every other early end is an error, and transfer.rs removes what it wrote.

use std::io::{BufRead, BufReader, Error, ErrorKind, Read};
use std::net::TcpStream;
use std::time::Duration;

/// The longest line of a chunked body (a size, or a field after the last chunk), and the most fields after it.
const LONGEST_LINE: u64 = 1024;
const MOST_FIELDS: usize = 100;
/// How long to look for bytes after the announced ones. Why so short: a machine can keep the connection open.
const LOOK_FOR_MORE: Duration = Duration::from_millis(250);

/// How the end of the body is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Framing {
    /// The announced bytes (Content-Length).
    Length(u64),
    /// Pieces, each with its size, and an empty one at the end (Transfer-Encoding: chunked).
    Chunked,
    /// Nothing is announced: the body ends with the connection. A dropped connection looks the same.
    Unannounced,
}

impl Framing {
    /// Reads the head of an answer. A length that is no number, or two that differ, is an error.
    pub fn of(head: &str) -> Result<Framing, String> {
        let fields = |wanted: &'static str| {
            head.lines()
                .skip(1)
                .filter_map(|line| line.split_once(':'))
                .filter(move |(name, _)| name.trim().eq_ignore_ascii_case(wanted))
                .map(|(_, value)| value.trim())
        };
        let mut encodings = fields("Transfer-Encoding").filter(|value| !value.eq_ignore_ascii_case("identity"));
        if let Some(encoding) = encodings.next() {
            // the sizes of the pieces count, also when a length is given (RFC (Request for Comments) 9112, 6.3)
            return match encoding.eq_ignore_ascii_case("chunked") && encodings.next().is_none() {
                true => Ok(Framing::Chunked),
                false => Err(format!("the answer is packed as {encoding}, which is not read")),
            };
        }
        let mut lengths = fields("Content-Length").flat_map(|value| value.split(',')).map(str::trim);
        let Some(first) = lengths.next() else {
            return Ok(Framing::Unannounced);
        };
        let is_number = !first.is_empty() && first.bytes().all(|digit| digit.is_ascii_digit());
        match first.parse() {
            Ok(length) if is_number && lengths.all(|other| other == first) => Ok(Framing::Length(length)),
            _ => Err("the announced length is not one number".into()),
        }
    }
}

/// The body. A read gives an error when the body ends before it should.
pub struct Body<'stream> {
    stream: &'stream TcpStream,
    source: BufReader<&'stream TcpStream>,
    framing: Framing,
    received: u64,
    /// The bytes still to come: of the body, or of the piece at work.
    left: u64,
    is_at_end: bool,
}

fn broken(why: String) -> Error {
    Error::new(ErrorKind::UnexpectedEof, why)
}

impl<'stream> Body<'stream> {
    pub fn new(stream: &'stream TcpStream, framing: Framing) -> Body<'stream> {
        let left = if let Framing::Length(length) = framing { length } else { 0 };
        Body {
            stream,
            source: BufReader::new(stream),
            framing,
            received: 0,
            left,
            is_at_end: false,
        }
    }

    /// Reads a line of a chunked body.
    fn line(&mut self) -> std::io::Result<String> {
        let mut line = String::new();
        self.source.by_ref().take(LONGEST_LINE).read_line(&mut line)?;
        match line.strip_suffix('\n') {
            Some(line) => Ok(line.trim_end_matches('\r').to_string()),
            None => Err(broken(format!(
                "the answer was cut after {} bytes, before its last piece",
                self.received
            ))),
        }
    }

    /// Reads the size of the next piece. The empty piece is the end, after the fields that can follow it.
    fn next_piece(&mut self) -> std::io::Result<()> {
        if self.received > 0 && !self.line()?.is_empty() {
            return Err(broken("a piece of the answer is not as long as it says".into()));
        }
        let line = self.line()?;
        let size = line.split(';').next().unwrap_or_default().trim();
        let is_number = !size.is_empty() && size.bytes().all(|digit| digit.is_ascii_hexdigit());
        self.left = u64::from_str_radix(size, 16)
            .ok()
            .filter(|_| is_number)
            .ok_or_else(|| broken("a piece of the answer has no size".into()))?;
        if self.left > 0 {
            return Ok(());
        }
        for _ in 0..MOST_FIELDS {
            if self.line()?.is_empty() {
                self.is_at_end = true;
                return Ok(());
            }
        }
        Err(broken("the answer has too many fields at its end".into()))
    }

    /// Fails when bytes come after the announced ones: then the length, or the file, is not what it should be.
    pub fn check_end(&mut self) -> Result<(), String> {
        let Framing::Length(length) = self.framing else {
            return Ok(());
        };
        let _ = self.stream.set_read_timeout(Some(LOOK_FOR_MORE));
        // silence, or a connection that was closed hard, is no byte more
        match self.source.read(&mut [0]) {
            Ok(count) if count > 0 => Err(format!("more came than the announced {length} bytes")),
            _ => Ok(()),
        }
    }
}

impl Read for Body<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.framing == Framing::Chunked && self.left == 0 && !self.is_at_end {
            self.next_piece()?;
        }
        let most = match self.framing {
            Framing::Unannounced => bytes.len(),
            _ => bytes.len().min(usize::try_from(self.left).unwrap_or(usize::MAX)),
        };
        if most == 0 {
            return Ok(0);
        }
        let count = self.source.read(&mut bytes[..most]).map_err(|error| {
            Error::new(error.kind(), format!("the connection failed after {} bytes: {error}", self.received))
        })?;
        self.received += count as u64;
        match (self.framing, count) {
            (Framing::Length(length), 0) => {
                Err(broken(format!("the answer was cut: {} of {length} bytes came", self.received)))
            }
            (Framing::Chunked, 0) => Err(broken(format!("the answer was cut after {} bytes, inside a piece", self.received))),
            (Framing::Unannounced, _) => Ok(count),
            _ => {
                self.left -= count as u64;
                Ok(count)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::{fetch_into, Fetched};
    use std::io::Write;
    use std::net::{Shutdown, TcpListener};

    /// Fetches from a machine that sends exactly `answer` and closes. Gives the result and the names in the folder.
    fn fetch(what: &str, answer: Vec<u8>) -> (Result<Fetched, String>, Vec<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request).unwrap();
            let _ = stream.write_all(&answer);
            let _ = stream.shutdown(Shutdown::Write);
            // until the other side closes: a close with unread bytes would reset the connection
            let _ = stream.read(&mut request);
        });
        let folder = std::env::temp_dir().join(format!("wbs-mos-body-{}-{port}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let result = fetch_into(&format!("http://127.0.0.1:{port}/clip.wav"), "127.0.0.1", &folder.join("clip.wav"));
        server.join().unwrap();
        if let Ok(fetched) = &result {
            assert_eq!(std::fs::read(&fetched.path).unwrap(), b"0123456789", "{what}");
        }
        let names = std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        std::fs::remove_dir_all(&folder).unwrap();
        (result, names)
    }

    fn answer(fields: &str, body: &str) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\n{fields}\r\n{body}").into_bytes()
    }

    #[test]
    fn a_whole_answer_is_kept() {
        for (what, fields, body, is_checked) in [
            ("a length", "content-length: 10\r\n", "0123456789", true),
            ("the length two times", "Content-Length: 10\r\nContent-Length: 10\r\n", "0123456789", true),
            ("pieces", "Transfer-Encoding: chunked\r\n", "4;name=1\r\n0123\r\n6\r\n456789\r\n0\r\n\r\n", true),
            ("pieces with fields at the end", "Transfer-Encoding: chunked\r\n", "4\r\n0123\r\n6\r\n456789\r\n0\r\nA: 1\r\n\r\n", true),
            ("no length", "", "0123456789", false),
        ] {
            let (result, names) = fetch(what, answer(fields, body));
            let fetched = result.unwrap();
            assert_eq!((fetched.bytes, fetched.is_length_checked), (10, is_checked), "{what}");
            assert_eq!(names, ["clip.wav"], "{what}");
        }
    }

    #[test]
    fn an_answer_that_is_not_what_it_announced_leaves_nothing_and_says_why() {
        for (what, fields, body, reason) in [
            ("dropped early", "Content-Length: 10\r\n", "0123", "4 of 10 bytes came"),
            ("dropped at once", "Content-Length: 10\r\n", "", "0 of 10 bytes came"),
            ("too much", "Content-Length: 4\r\n", "0123456789", "more came than the announced 4 bytes"),
            ("cut inside a piece", "Transfer-Encoding: chunked\r\n", "A\r\n0123", "after 4 bytes, inside a piece"),
            ("cut between two pieces", "Transfer-Encoding: chunked\r\n", "4\r\n0123\r\n", "before its last piece"),
            ("cut in the last piece", "Transfer-Encoding: chunked\r\n", "4\r\n0123\r\n0\r\n", "before its last piece"),
            ("pieces and a length", "Content-Length: 4\r\nTransfer-Encoding: chunked\r\n", "4\r\n0123\r\n", "before its last piece"),
            ("a piece that is too long", "Transfer-Encoding: chunked\r\n", "2\r\n0123\r\n0\r\n\r\n", "not as long as it says"),
            ("a piece without a size", "Transfer-Encoding: chunked\r\n", "+4\r\n0123\r\n0\r\n\r\n", "has no size"),
            ("a packed answer", "Transfer-Encoding: gzip\r\n", "0123", "packed as gzip"),
            ("two lengths", "Content-Length: 4\r\nContent-Length: 10\r\n", "0123", "not one number"),
            ("a length that is no number", "Content-Length: -1\r\n", "0123", "not one number"),
            ("a length above the limit", "Content-Length: 99999999999999\r\n", "0123", "larger than"),
        ] {
            let (result, names) = fetch(what, answer(fields, body));
            let why = result.unwrap_err();
            assert!(why.contains(reason), "{what}: {why}");
            assert_eq!(names, Vec::<String>::new(), "{what}");
        }
    }
}
