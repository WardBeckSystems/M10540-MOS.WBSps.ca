# M10540 MOS

<!-- made:top -->
| Module | What it does | Live module | Archive document | Core code |
|---|---|---|---|---|
| **M10540 MOS Link** | THE TAP A MOS DEVICE AND A NEWSROOM SYSTEM | [#discovery](https://xtm.wbsps.ca/#discovery) | new module | [wbs-mos](https://github.com/WardBeckSystems/M10540-MOS.WBSps.ca/tree/main/rust/src) |
| **M10540 MOS Running Orders** | THE RUNDOWNS, BOTH WAYS | [#discovery](https://xtm.wbsps.ca/#discovery) | new module | [wbs-mos](https://github.com/WardBeckSystems/M10540-MOS.WBSps.ca/tree/main/rust/src) |
| **M10540 MOS Objects** | THE TAP'S OBJECTS AND THE DEVICES' | [#discovery](https://xtm.wbsps.ca/#discovery) | new module | [wbs-mos](https://github.com/WardBeckSystems/M10540-MOS.WBSps.ca/tree/main/rust/src) |
| **M10540 MOS Monitor** | EVERY MOS MESSAGE, IN AND OUT | [#discovery](https://xtm.wbsps.ca/#discovery) | new module | [wbs-mos](https://github.com/WardBeckSystems/M10540-MOS.WBSps.ca/tree/main/rust/src) |
<!-- /made:top -->

The MOS protocol (Media Object Server, [mosprotocol.com](https://mosprotocol.com/current-version/)) in the Ward-Beck
Audio Tap, both ways. The Tap is a MOS device to newsroom computer systems (ENPS, iNEWS, Octopus, OpenMedia …): they
send it their running orders, play them and ask for its objects. And it is a newsroom system to MOS devices
(character generators, video servers, prompters): it sends them its own running orders, cues and plays their items, and
asks for their objects. In the XTM: CONTROL → MOS. The number is the lower MOS port.

Profiles 0 to 7, from the MOS 4.0 and 2.8.5 documents (no code of another MOS library is used):

| Profile | Messages |
|---|---|
| 0 basic | heartbeat, reqMachInfo, listMachInfo, keepAlive (4.0) |
| 1 objects | mosObj, mosReqObj, mosReqAll (with its pause), mosListAll, mosAck |
| 2 running orders | roCreate, roReplace, roMetadataReplace, roDelete, roReq, roList, roReqAll, roListAll, roReadyToAir, roElementStat, roAck, roElementAction (INSERT, REPLACE, MOVE, DELETE, SWAP of stories and items), and the 2.8 single-purpose roStory… / roItem… messages, which 4.0 still accepts |
| 3 search and creation | mosObjCreate, mosReqObjAction (NEW, UPDATE, DELETE), mosItemReplace, mosReqSearchableSchema, mosListSearchableSchema, mosReqObjList (general search and simple searchField paths), mosObjList |
| 4 story bodies | roStorySend |
| 5 item control | roCtrl (READY, EXECUTE, PAUSE, STOP, SIGNAL at the order, story or item), roItemCue |
| 6 redirection | fully qualified MOS IDs (`wbs.<machine>.mos`); an item of another machine that comes with an http:// `<objPath>` on the machine that sent the order is copied into the media folder (streamed, at most 4 GiB, 4 at a time, 256 kept; no local paths, no other machine) and kept as one of the Tap's objects; the Tap's own files are served as `GET /mos/media/<file>` on the WebSocket port, and an object made with a `file` carries that `<objPaths>`; the media files and the WebSocket check the Host and the Origin as the Tap's other module ports do |
| 7 story editing by the MOS | roReqStoryAction (NEW, UPDATE, DELETE, MOVE), passed on to every device the order went to |

The wire:

- MOS 2.8.5 on TCP: lower port 10540, upper 10541, query 10542 (`WBS_MOS_LOWER`, `WBS_MOS_UPPER`, `WBS_MOS_QUERY`). The
  text is UCS-2 high byte first, as the spec says; a connection that speaks UTF-8 or the low byte first is answered in
  its own encoding.
- MOS 4.0 on a WebSocket: `ws://<host>:10543/mos/Communication?mosID=…&ncsID=…&channel=mom|ro|aux` (`WBS_MOS_WEBSOCKET`),
  passive mode (`passive=true`) both ways, and keepAlive on a quiet link.
- One message at a time on each port of each peer: the next goes when the last is answered. No answer in 10 s: the
  connection is made again and the message sent again with the same messageID, three times. A message sent again is
  answered again and not done twice. The last messageID outlives a restart.
- Every port listens on this computer only, unless the install profile opens it to the network (`linux/tap-ports.tsv`,
  `WBS_MOS_LIVE=1`).

The messages that mean something (not heartbeats or plain ACKs) also go on the XTM's loudness timeline
(`GET /api/mos/timeline`).

## How to use

<!-- made:use -->
Open the XTM at [#discovery](https://xtm.wbsps.ca/#discovery). The [Ward-Beck Audio Tap](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap) must run on the same computer.

**M10540 MOS Link**

1. TYPE the MOS ID and NCS ID.
2. PUSH KEEP IDS.
3. TYPE HOST and ITS ID of a peer.
4. PICK what IT IS.
5. PUSH ADD.
6. WATCH it under PEERS.

**M10540 MOS Running Orders**

1. TYPE a NEW ORDER ID.
2. PUSH MAKE.
3. PICK a MOS device in TO.
4. PUSH SEND.
5. PICK an item.
6. PUSH PLAY.
7. WATCH its status beside it.

**M10540 MOS Objects**

1. TYPE a SLUG.
2. PUSH MAKE.
3. PICK a MOS device in ASK.
4. PUSH ALL.
5. WATCH FROM MOS DEVICES fill.

**M10540 MOS Monitor**

1. PICK a line.
2. WATCH its whole message below.
3. PUSH PAUSE.
4. WATCH the lines stop.
<!-- /made:use -->

## API

```
GET  /api/mos                     settings, ports, peers with their links, running orders and objects of both sides, counts, events
GET  /api/mos?order=<roID>[&ncs=<ncsID>]   one running order whole
GET  /api/mos/monitor?since=n     every message in and out, five minutes
GET  /api/mos/timeline?since=ms   the marks of the loudness timeline
POST /api/mos                     {"settings"} | {"peer"} | {"remove_peer"} | {"send": {peer, xml}} | {"request": {peer, kind, …}}
                                  | {"order"} | {"order_send"} | {"control"} | {"object"} | {"remove_object"} | {"status"}
POST /api/mos/monitor             {"pause": true|false} | {"clear": true}
```

`rust/src/lib.rs` says each field. `cargo test -p wbs-mos` runs the Tap as a newsroom system against itself as a MOS
device over real sockets, TCP and WebSocket.
