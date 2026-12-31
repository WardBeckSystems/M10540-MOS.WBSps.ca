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
//! - An item that comes in a running order with another machine's mosID and an http:// `<objPath>` on the machine
//!   that sent the order is fetched into the media folder, once, and kept as one of the Tap's objects (same objID, its objPaths now
//!   the Tap's own copy); each newsroom system is told (mosObj). Its state shows in GET /api/mos (`transfers`).
//! - A copy never replaces another one: when other bytes have its name already, it becomes `<name>-2` (`place`). The same
//!   object copied again after a restart gets the file that is there, when it is still the same.
//! - A copy is finished only when every announced byte came (body.rs). An answer that announces no length is kept, and its
//!   transfer says `length_checked: false`. MOS itself gives no size in bytes: `objDur` is a time.
//! - A file is never held whole in memory: it is streamed to the disk and from the disk. The media folder has a quota
//!   (WBS_MOS_MEDIA_QUOTA, bytes; else 16 GiB); a copy that would pass it is refused and its partial file removed.

use crate::body::{Body, Framing};
use crate::xml::Element;
use crate::{event, state};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// The largest file copied (bytes). Why: a wrong path must not fill the disk.
const LARGEST_FILE: u64 = 4 * 1024 * 1024 * 1024;
/// The most the media folder holds (bytes) when WBS_MOS_MEDIA_QUOTA is not set. Why: many files of an allowed size
/// must not fill the disk either (security audit 2026-12-24, M7).
const MEDIA_QUOTA: u64 = 16 * 1024 * 1024 * 1024;
/// The bytes of a copy taken from the network between two looks at the quota.
const COPY_CHUNK: u64 = 1024 * 1024;
/// How long a fetch waits for the other machine.
const FETCH_SECONDS: u64 = 20;
/// The most copies kept in the list, and the most fetched at one time. Why: a peer must not start copies without
/// limit (audit 2026-12-20, security F3).
const MOST_TRANSFERS: usize = 256;
const MOST_AT_ONCE: usize = 4;

/// The media folder, made when missing.
pub fn media_folder() -> PathBuf {
    let folder = std::env::var("WBS_MOS_MEDIA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| wbs_log::log_path().with_file_name("mos-media"));
    let _ = std::fs::create_dir_all(&folder);
    folder
}

/// The most the media folder holds (bytes): WBS_MOS_MEDIA_QUOTA, else MEDIA_QUOTA.
fn media_quota() -> u64 {
    std::env::var("WBS_MOS_MEDIA_QUOTA")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(MEDIA_QUOTA)
}

/// The bytes the files of a folder hold (partial copies too).
fn folder_bytes(folder: &Path) -> std::io::Result<u64> {
    let mut total = 0u64;
    for entry in std::fs::read_dir(folder)? {
        // a file that went away between the listing and this look (a copy just renamed) holds nothing under this name
        if let Ok(information) = entry?.metadata() {
            if information.is_file() {
                total = total.saturating_add(information.len());
            }
        }
    }
    Ok(total)
}

/// The most copies with one name.
const MOST_NAMES: usize = 1000;

/// The name of a copy while it arrives: the whole name of `destination`, a number, then `.partial`. Why: with the extension
/// replaced, `clip.mov` and `clip.mp4` copied together wrote into one file. Why the number: so did two objects whose files
/// have one name.
fn partial_path(destination: &Path) -> std::path::PathBuf {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let mut name = destination.as_os_str().to_owned();
    name.push(format!(".{}.partial", COUNT.fetch_add(1, Ordering::Relaxed)));
    name.into()
}

/// Tells whether two files have the same bytes.
fn same_bytes(first: &Path, second: &Path) -> std::io::Result<bool> {
    let (first, second) = (std::fs::File::open(first)?, std::fs::File::open(second)?);
    if first.metadata()?.len() != second.metadata()?.len() {
        return Ok(false);
    }
    let mut first = BufReader::with_capacity(COPY_CHUNK as usize, first);
    let mut second = BufReader::with_capacity(COPY_CHUNK as usize, second);
    loop {
        let (left, right) = (first.fill_buf()?, second.fill_buf()?);
        let count = left.len().min(right.len());
        if count == 0 {
            return Ok(left.len() == right.len());
        }
        if left[..count] != right[..count] {
            return Ok(false);
        }
        first.consume(count);
        second.consume(count);
    }
}

/// Gives the finished copy `partial` the name `destination`, or `<name>-2`, `<name>-3` … when other bytes have it. When a
/// file has the same bytes, that file stays and the copy goes. Gives the path of the file.
///
/// Why (WardBeckSystems/WBSps.ca-Site-building-tools#144): two files of one name from different folders of one machine
/// replaced each other, and a copy after a restart replaced the first one.
fn place(partial: &Path, destination: &Path) -> std::io::Result<PathBuf> {
    // one at a time, so that two copies cannot take one name on a disk without hard links
    static PLACING: Mutex<()> = Mutex::new(());
    let _placing = crate::lock(&PLACING);
    let stem = destination.file_stem().unwrap_or_default().to_string_lossy();
    let ending = destination
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    let mut candidate = destination.to_path_buf();
    for number in 2..=MOST_NAMES {
        if candidate.symlink_metadata().is_err() {
            // the link refuses a name that is taken; a disk without links gets the rename
            if std::fs::hard_link(partial, &candidate).is_ok() {
                std::fs::remove_file(partial)?;
            } else {
                std::fs::rename(partial, &candidate)?;
            }
            return Ok(candidate);
        }
        if same_bytes(partial, &candidate).unwrap_or(false) {
            std::fs::remove_file(partial)?;
            return Ok(candidate);
        }
        candidate = destination.with_file_name(format!("{stem}-{number}{ending}"));
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// Streams `source` into the file `partial` a chunk at a time, refused past `largest` bytes for this file or when
/// the files of its folder would hold more than `quota` bytes. Gives the byte count.
fn store(source: &mut impl Read, partial: &Path, largest: u64, quota: u64) -> Result<u64, String> {
    // one look and write at a time, so copies that run together cannot each take the same free space
    static WRITING: Mutex<()> = Mutex::new(());
    let folder = partial.parent().ok_or("no media folder")?;
    let mut file = std::fs::File::create(partial)
        .map_err(|create_error| format!("{}: {create_error}", partial.display()))?;
    let mut chunk = Vec::new();
    let mut total = 0u64;
    loop {
        chunk.clear();
        let count = source
            .by_ref()
            .take(COPY_CHUNK)
            .read_to_end(&mut chunk)
            .map_err(|read_error| read_error.to_string())? as u64;
        if count == 0 {
            return Ok(total);
        }
        total += count;
        if total > largest {
            return Err(format!("larger than {largest} bytes"));
        }
        let _writing = crate::lock(&WRITING);
        let used = folder_bytes(folder).map_err(|folder_error| folder_error.to_string())?;
        if used.saturating_add(count) > quota {
            return Err(format!("the media folder is full (quota {quota} bytes)"));
        }
        file.write_all(&chunk)
            .map_err(|write_error| write_error.to_string())?;
    }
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

/// Gives the name of the copy of an item's file: the family with the file's own name, or with the object's ID when that is
/// too long. None when neither is a safe name.
///
/// Why: all three texts come from the newsroom. A name that is not cleaned could be a place outside the media folder.
fn name_of_copy(family: &str, path: &str, object_id: &str) -> Option<String> {
    safe_name(&format!("{family}_{}", file_name_of(path)))
        .or_else(|| safe_name(&format!("{family}_{object_id}")))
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
pub fn serve(mut stream: TcpStream, request_path: &str, allowed: bool) {
    let answer = |stream: &mut TcpStream, status: &str, body: &[u8], kind: &str| {
        let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let _ = stream
            .write_all(head.as_bytes())
            .and_then(|_| stream.write_all(body));
    };
    // the guard's verdict on the Host and the Origin (link.rs): a page of another site, or a rebound name, gets 403
    if !allowed {
        answer(&mut stream, "403 Forbidden", b"refused\n", "text/plain");
        return;
    }
    let name = request_path.trim_start_matches("/mos/media/");
    let file = safe_name(&wbs_common::percent_decode(name))
        .filter(|safe| safe == name && !safe.ends_with(".partial"))
        .map(|safe| media_folder().join(safe));
    let opened = file.and_then(|path| {
        let file = std::fs::File::open(path).ok()?;
        let information = file.metadata().ok().filter(std::fs::Metadata::is_file)?;
        Some((file, information.len()))
    });
    match opened {
        // streamed from the disk: a large file is never held in memory
        Some((file, length)) => {
            // a caller that stops reading must not hold the thread and the file for ever
            let _ = stream.set_write_timeout(Some(Duration::from_secs(FETCH_SECONDS)));
            let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
            let _ = stream
                .write_all(head.as_bytes())
                .and_then(|_| std::io::copy(&mut file.take(length), &mut stream));
        }
        None => answer(
            &mut stream,
            "404 Not Found",
            b"no such file\n",
            "text/plain",
        ),
    }
}

/// A finished copy.
#[derive(Debug, PartialEq)]
pub struct Fetched {
    pub bytes: u64,
    /// Where the file is. It is not the path asked for when other bytes have that name (`place`).
    pub path: PathBuf,
    /// False: the answer announced no length, so nobody can tell whether the connection dropped.
    pub is_length_checked: bool,
}

/// Copies a file of `<objPath>` into `destination`: http:// only, and only from `sender` (the address of the peer that
/// sent the running order), streamed to the disk and refused past LARGEST_FILE or the media folder's quota, or
/// when its length is not the announced one.
///
/// Why (business case audit 2026-12-20, security F1 and F3): a local path or file:// let any peer copy any file the
/// user can read and then download it from the media folder, and any http:// address let a peer make the Tap fetch
/// another machine's or its own pages (server-side request forgery). The parent MOS (Media Object Server protocol)
/// device of profile 6 is the one that sent the item, so the copy comes from that machine and no other.
pub fn fetch_into(path: &str, sender: &str, destination: &std::path::Path) -> Result<Fetched, String> {
    let Some(rest) = path.strip_prefix("http://") else {
        return Err(format!(
            "{path}: only http:// from the sending machine is copied"
        ));
    };
    let (authority, request_path) = rest
        .split_once('/')
        .map(|(authority, request_path)| (authority, format!("/{request_path}")))
        .unwrap_or((rest, "/".into()));
    let address = if authority
        .rsplit_once(':')
        .is_some_and(|(_, port)| port.parse::<u16>().is_ok())
    {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    // the sender's addresses: an address, or the name of a peer that is set by hand
    let sender_addresses: Vec<std::net::IpAddr> = (sender, 0)
        .to_socket_addrs()
        .map(|found| found.map(|socket| socket.ip()).collect())
        .unwrap_or_default();
    let targets: Vec<_> = address
        .to_socket_addrs()
        .map_err(|resolve_error| format!("{address}: {resolve_error}"))?
        .collect();
    let Some(target) = targets
        .iter()
        .find(|target| sender_addresses.contains(&target.ip()))
        .copied()
    else {
        return Err(format!(
            "{address} is not the machine that sent the order ({sender})"
        ));
    };
    let mut stream = TcpStream::connect_timeout(&target, Duration::from_secs(FETCH_SECONDS))
        .map_err(|connect_error| format!("{address}: {connect_error}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(FETCH_SECONDS)));
    stream
        .write_all(
            format!(
                "GET {request_path} HTTP/1.0\r\nHost: {authority}\r\nUser-Agent: wbs-mos\r\n\r\n"
            )
            .as_bytes(),
        )
        .map_err(|write_error| write_error.to_string())?;
    // the head, up to the blank line (at most 16 kilobytes)
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024
            || stream
                .read(&mut byte)
                .map_err(|read_error| read_error.to_string())?
                == 0
        {
            return Err("no HTTP answer".into());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    let status = head
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .to_string();
    if status != "200" {
        return Err(format!("{path}: HTTP {status}"));
    }
    let framing = Framing::of(&head).map_err(|why| format!("{path}: {why}"))?;
    if matches!(framing, Framing::Length(length) if length > LARGEST_FILE) {
        return Err(format!("{path}: larger than {LARGEST_FILE} bytes"));
    }
    let mut body = Body::new(&stream, framing);
    let partial = partial_path(destination);
    let placed = store(&mut body, &partial, LARGEST_FILE, media_quota()).and_then(|bytes| {
        body.check_end()?;
        let path = place(&partial, destination).map_err(|place_error| place_error.to_string())?;
        Ok(Fetched {
            bytes,
            path,
            is_length_checked: framing != Framing::Unannounced,
        })
    });
    placed.map_err(|why| {
        let _ = std::fs::remove_file(&partial);
        format!("{path}: {why}")
    })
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
pub fn follow(items: Vec<Element>, sender: &str) {
    let own = state().settings.mos_id.clone();
    for item in items {
        let (mos_id, object_id) = (item.text_of("mosID"), item.text_of("objID"));
        if mos_id.is_empty() || mos_id == own || object_id.is_empty() {
            continue;
        }
        // a copy must not take the place of a recording of the Tap
        if let Err(why) = crate::assets::refuse_offered(&object_id) {
            event(why);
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
            let fetching = current
                .transfers
                .values()
                .filter(|transfer| transfer["state"] == "fetching")
                .count();
            if fetching >= MOST_AT_ONCE
                || (current.transfers.len() >= MOST_TRANSFERS
                    && !current.transfers.contains_key(&key))
            {
                drop(current);
                event(format!(
                    "copy of {object_id} from {mos_id}: refused, too many copies"
                ));
                continue;
            }
            current.transfers.insert(key.clone(), json!({"mosID": mos_id, "objID": object_id, "from": path, "state": "fetching", "bytes": 0}));
        }
        let sender = sender.to_string();
        wbs_common::spawn_named("mos-transfer", move || copy(&key, &item, &path, &sender));
    }
}

/// Fetches one item's file and keeps it as one of the Tap's objects.
fn copy(key: &str, item: &Element, path: &str, sender: &str) {
    let mos_id = item.text_of("mosID");
    let family = fully_qualified(&mos_id)
        .map(|(family, machine)| format!("{family}-{machine}"))
        .unwrap_or_else(|| mos_id.replace('.', "-"));
    let name = name_of_copy(&family, path, &item.text_of("objID"));
    let result = match &name {
        Some(name) => fetch_into(path, sender, &media_folder().join(name)),
        None => Err("the name of the file is too long".into()),
    };
    let name = name.unwrap_or_default();
    let finished = match result {
        Ok(Fetched {
            bytes: size,
            path: placed,
            is_length_checked,
        }) => {
            let name = placed
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or(name);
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
                "copied {} from {mos_id}: {size} bytes{}",
                item.text_of("objID"),
                if is_length_checked { "" } else { ", length not announced" }
            ));
            json!({"state": "done", "bytes": size, "file": name, "length_checked": is_length_checked})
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

    /// A copy has a name inside the media folder, also when the file's own name is too long.
    #[test]
    fn a_copy_stays_in_the_media_folder() {
        assert_eq!(name_of_copy("aveed-server2", "http://h/clip.mxf", "M1"), Some("aveed-server2_clip.mxf".into()));
        let long = format!("http://h/{}.mxf", "a".repeat(300));
        assert_eq!(name_of_copy("aveed-server2", &long, "M1"), Some("aveed-server2_M1".into()));
        assert_eq!(name_of_copy("/srv/other/x", &long, "/../y"), Some("_srv_other_x__.._y".into()));
        assert_eq!(name_of_copy("aveed-server2", &long, &"b".repeat(300)), None);
    }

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
    fn keeps_the_media_folder_within_its_quota() {
        let folder = std::env::temp_dir().join(format!("wbs-mos-quota-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let kept = vec![7u8; 3 * COPY_CHUNK as usize];
        let size = kept.len() as u64;
        assert_ne!(partial_path(&folder.join("clip.mov")), partial_path(&folder.join("clip.mov")));
        let first = folder.join("first.partial");
        assert_eq!(store(&mut kept.as_slice(), &first, size, size), Ok(size));
        assert_eq!(std::fs::read(&first).unwrap(), kept);
        // the folder is full: not one more byte
        let second = folder.join("second.partial");
        assert!(store(&mut [1u8].as_slice(), &second, size, size)
            .unwrap_err()
            .contains("full"));
        assert_eq!(folder_bytes(&folder).unwrap(), size);
        // room for part of a file: stopped at the quota, not written past it
        assert!(store(&mut kept.as_slice(), &second, size, size + COPY_CHUNK).is_err());
        assert_eq!(folder_bytes(&folder).unwrap(), size + COPY_CHUNK);
        // one file past the largest size, with room in the folder
        assert!(store(&mut kept.as_slice(), &second, size - 1, 4 * size)
            .unwrap_err()
            .contains("larger"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Two objects whose files have one name, and the same objects again after a restart (tools #144).
    #[test]
    fn a_copy_never_replaces_another() {
        let folder = std::env::temp_dir().join(format!("wbs-mos-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let destination = folder.join("quantum-server_clip.wav");
        let arrive = |bytes: &[u8]| {
            let partial = partial_path(&destination);
            std::fs::write(&partial, bytes).unwrap();
            let placed = place(&partial, &destination).unwrap();
            assert_eq!(std::fs::read(&placed).unwrap(), bytes);
            placed.file_name().unwrap().to_string_lossy().into_owned()
        };
        assert_eq!(arrive(b"monday"), "quantum-server_clip.wav");
        assert_eq!(arrive(b"friday"), "quantum-server_clip-2.wav");
        // after a restart, in the other order: each finds its own file, and nothing is added
        assert_eq!(arrive(b"friday"), "quantum-server_clip-2.wav");
        assert_eq!(arrive(b"monday"), "quantum-server_clip.wav");
        // the other machine changed its file: the first copy stays
        assert_eq!(arrive(b"sunday, longer"), "quantum-server_clip-3.wav");
        assert_eq!(std::fs::read(&destination).unwrap(), b"monday");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3);
        std::fs::remove_dir_all(&folder).unwrap();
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
