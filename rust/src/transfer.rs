// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MOS (Media Object Server protocol) profile 6, redirection: an item of a running order whose object another
//! machine holds is copied here, and the Tap's own objects say where to copy them from.
//!
//! MOS 4.0, 2.7: a machine of profile 6 has a fully qualified MOS ID (`<family>.<machine>[.<location>][.<enterprise>].mos`)
//! and copies the objects of items that name another machine, "using methods independent of the MOS Protocol"; the
//! `<objPaths>` of the item (4.1.7) say where the file is. Here:
//! - The Tap's media folder (WBS_MOS_MEDIA, else mos-media beside the log) holds the Tap's own files. They are served
//!   as plain HTTP (HyperText Transfer Protocol) on the MOS WebSocket port: `GET /mos/media/<file>`. An object made
//!   with a file gets an `<objPaths>` with that address.
//! - An item that comes in a running order with another machine's mosID and an `<objPath>` (http:// or a local
//!   path) is fetched into the media folder, once, and kept as one of the Tap's objects (same objID, its objPaths now
//!   the Tap's own copy); each newsroom system is told (mosObj). Its state shows in GET /api/mos (`transfers`).

use crate::xml::Element;
use crate::{event, state};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

/// The largest file copied (bytes). Why: a wrong path must not fill the disk.
const LARGEST_FILE: u64 = 4 * 1024 * 1024 * 1024;
/// How long a fetch waits for the other machine.
const FETCH_SECONDS: u64 = 20;

/// The media folder, made when missing.
pub fn media_folder() -> PathBuf {
    let folder = std::env::var("WBS_MOS_MEDIA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| wbs_log::log_path().with_file_name("mos-media"));
    let _ = std::fs::create_dir_all(&folder);
    folder
}

/// Gives a file name that is safe in the media folder (letters, digits, '.', '-', '_'; no leading '.'), or None.
pub fn safe_name(name: &str) -> Option<String> {
    let cleaned: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_start_matches('.').to_string();
    (!cleaned.is_empty() && cleaned.len() <= 200).then_some(cleaned)
}

/// Gives (family, machine) of a fully qualified MOS ID, or None when the ID is not one.
pub fn fully_qualified(identifier: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = identifier.split('.').collect();
    if parts.len() < 3
        || parts.len() > 5
        || !parts.last()?.eq_ignore_ascii_case("mos")
        || parts.iter().any(|part| part.is_empty())
    {
        return None;
    }
    Some((parts[0].to_string(), parts[1].to_string()))
}

/// The address the other machines fetch the Tap's files from (WBS_MOS_MEDIA_BASE, else
/// http://<host>.local:<WebSocket port>/mos/media/).
pub fn media_base() -> String {
    std::env::var("WBS_MOS_MEDIA_BASE").unwrap_or_else(|_| {
        format!(
            "http://{}:{}/mos/media/",
            wbs_sdp::mdns_host().trim_end_matches('.'),
            crate::websocket_port()
        )
    })
}

/// The `<objPaths>` of one of the Tap's files.
pub fn own_paths(file: &str) -> Element {
    Element::new("objPaths").with(
        Element::text_element("objPath", &format!("{}{file}", media_base()))
            .with_attribute("techDescription", "file"),
    )
}

/// Answers a plain HTTP GET of a media file on the WebSocket port (the request line already read).
pub fn serve(mut stream: TcpStream, request_path: &str) {
    let answer = |stream: &mut TcpStream, status: &str, body: &[u8], kind: &str| {
        let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let _ = stream
            .write_all(head.as_bytes())
            .and_then(|_| stream.write_all(body));
    };
    let name = request_path.trim_start_matches("/mos/media/");
    let file = safe_name(&wbs_common::pct_decode(name))
        .filter(|safe| safe == name)
        .map(|safe| media_folder().join(safe));
    match file.and_then(|path| std::fs::read(path).ok()) {
        Some(bytes) => answer(&mut stream, "200 OK", &bytes, "application/octet-stream"),
        None => answer(
            &mut stream,
            "404 Not Found",
            b"no such file\n",
            "text/plain",
        ),
    }
}

/// Reads a file from a path of `<objPath>`: http:// (no TLS (Transport Layer Security)), file://, or a local path.
pub fn fetch(path: &str) -> Result<Vec<u8>, String> {
    if let Some(rest) = path.strip_prefix("http://") {
        return fetch_http(rest);
    }
    let local = path.strip_prefix("file://").unwrap_or(path);
    if local.starts_with('/') {
        let size = std::fs::metadata(local)
            .map_err(|read_error| format!("{local}: {read_error}"))?
            .len();
        if size > LARGEST_FILE {
            return Err(format!("{local}: larger than {LARGEST_FILE} bytes"));
        }
        return std::fs::read(local).map_err(|read_error| format!("{local}: {read_error}"));
    }
    Err(format!(
        "{path}: only http://, file:// and local paths are fetched here"
    ))
}

/// One HTTP GET (HTTP/1.0: the answer ends when the connection closes), with one redirect followed at most.
fn fetch_http(rest: &str) -> Result<Vec<u8>, String> {
    let (authority, path) = rest
        .split_once('/')
        .map(|(authority, path)| (authority, format!("/{path}")))
        .unwrap_or((rest, "/".into()));
    let address = if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    let target = address
        .to_socket_addrs()
        .map_err(|resolve_error| format!("{address}: {resolve_error}"))?
        .next()
        .ok_or_else(|| format!("{address}: no address"))?;
    let mut stream = TcpStream::connect_timeout(&target, Duration::from_secs(FETCH_SECONDS))
        .map_err(|connect_error| format!("{address}: {connect_error}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(FETCH_SECONDS)));
    stream
        .write_all(
            format!("GET {path} HTTP/1.0\r\nHost: {authority}\r\nUser-Agent: wbs-mos\r\n\r\n")
                .as_bytes(),
        )
        .map_err(|write_error| write_error.to_string())?;
    let mut received = Vec::new();
    stream
        .take(LARGEST_FILE + 64 * 1024)
        .read_to_end(&mut received)
        .map_err(|read_error| format!("{address}: {read_error}"))?;
    let split = received
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or("no HTTP answer")?;
    let head = String::from_utf8_lossy(&received[..split]).to_string();
    let status = head.split_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(format!("http://{rest}: HTTP {status}"));
    }
    Ok(received[split + 4..].to_vec())
}

/// The file name of a path: what follows its last '/' or '\' (MOS 2.8.5: "the full filename, including the asset's
/// extension").
fn file_name_of(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Copies each item of a running order whose object another machine holds (once each). Why: profile 6.
pub fn follow(items: Vec<Element>) {
    let own = state().settings.mos_id.clone();
    for item in items {
        let (mos_id, object_id) = (item.text_of("mosID"), item.text_of("objID"));
        if mos_id.is_empty() || mos_id == own || object_id.is_empty() {
            continue;
        }
        let Some(path) = item
            .child("objPaths")
            .and_then(|paths| paths.child("objPath"))
            .map(Element::text)
            .filter(|path| !path.is_empty())
        else {
            continue;
        };
        let key = format!("{mos_id}/{object_id}");
        {
            let mut current = state();
            if current
                .transfers
                .get(&key)
                .is_some_and(|transfer| transfer["state"] != "failed")
            {
                continue;
            }
            current.transfers.insert(key.clone(), json!({"mosID": mos_id, "objID": object_id, "from": path, "state": "fetching", "bytes": 0}));
        }
        wbs_common::spawn_named("mos-transfer", move || copy(&key, &item, &path));
    }
}

/// Fetches one item's file and keeps it as one of the Tap's objects.
fn copy(key: &str, item: &Element, path: &str) {
    let mos_id = item.text_of("mosID");
    let family = fully_qualified(&mos_id)
        .map(|(family, machine)| format!("{family}-{machine}"))
        .unwrap_or_else(|| mos_id.replace('.', "-"));
    let name = safe_name(&format!("{family}_{}", file_name_of(path)))
        .unwrap_or_else(|| format!("{family}_{}", item.text_of("objID")));
    let result = fetch(path).and_then(|bytes| {
        std::fs::write(media_folder().join(&name), &bytes)
            .map_err(|write_error| format!("{name}: {write_error}"))?;
        Ok(bytes.len())
    });
    let finished = match result {
        Ok(size) => {
            let fields = Element::new("mosObj")
                .with_text("objID", &item.text_of("objID"))
                .with_text(
                    "objSlug",
                    &Some(item.text_of("itemSlug"))
                        .filter(|slug| !slug.is_empty())
                        .unwrap_or_else(|| item.text_of("objID")),
                )
                .with_optional("mosAbstract", item.optional_text("mosAbstract").as_deref())
                .with(own_paths(&name))
                .with_text("description", &format!("copied from {mos_id} ({path})"));
            let exists = state()
                .objects
                .iter()
                .any(|object| object.text_of("objID") == item.text_of("objID"));
            let made = crate::handle::create_object(
                &fields,
                exists.then(|| item.text_of("objID")).as_deref(),
            );
            if let Ok(object) = &made {
                crate::handle::tell_newsroom_peers(object.clone());
            }
            event(format!(
                "copied {} from {mos_id}: {size} bytes",
                item.text_of("objID")
            ));
            json!({"state": "done", "bytes": size, "file": name})
        }
        Err(why) => {
            event(format!(
                "copy of {} from {mos_id}: {why}",
                item.text_of("objID")
            ));
            json!({"state": "failed", "error": why})
        }
    };
    let mut current = state();
    if let Some(Value::Object(transfer)) = current.transfers.get_mut(key) {
        if let Value::Object(changes) = finished {
            transfer.extend(changes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_a_fully_qualified_mos_id() {
        assert_eq!(
            fully_qualified("aveed.server2.camden.cbs.mos"),
            Some(("aveed".into(), "server2".into()))
        );
        assert_eq!(
            fully_qualified("Quantuml.VidServ2.mos"),
            Some(("Quantuml".into(), "VidServ2".into()))
        );
        assert_eq!(fully_qualified("aircache.newscenter.com"), None);
        assert_eq!(fully_qualified("a..mos"), None);
    }

    #[test]
    fn keeps_file_names_in_the_folder() {
        assert_eq!(safe_name("../../etc/passwd"), Some("_.._etc_passwd".into()));
        assert_eq!(safe_name("clip 1.mxf"), Some("clip_1.mxf".into()));
        assert_eq!(
            file_name_of("\\\\server\\media\\clip392.mxf"),
            "clip392.mxf"
        );
        assert_eq!(file_name_of("http://server/proxy/clip.wmv?x=1"), "clip.wmv");
    }
}
