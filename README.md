# M10540 MOS

<!-- made:blocks -->
## Block diagrams

Solid lines: audio or data. Dotted lines: side chain or control. What each block does: [BLOCKS.md](BLOCKS.md).

### M10540 MOS Link, Running Orders, Objects and Monitor

```mermaid
flowchart LR
    M10540__listen(["LISTEN 10540-10543"])
    M10540__access{{"PEER GUARD"}}
    M10540__decode["MESSAGE DECODE"]
    M10540__handle["MESSAGE HANDLER"]
    M10540__orders[("RUNNING ORDERS")]
    M10540__objects[("OBJECTS")]
    M10540__assets[["RECORDINGS IN RUNDOWNS"]]
    M10540__media["MEDIA COPY"]
    M10540__api[["API /api/mos"]]
    M10540__queues[("SEND QUEUES")]
    M10540__send(["PEER SOCKETS"])
    M10540__monitor[("MONITOR")]
    M10540__listen --> M10540__access
    M10540__access --> M10540__decode
    M10540__decode --> M10540__handle
    M10540__handle --> M10540__orders
    M10540__handle --> M10540__objects
    M10540__orders --> M10540__media
    M10540__media --> M10540__objects
    M10540__api -.-> M10540__orders
    M10540__api -.-> M10540__objects
    M10540__api --> M10540__queues
    M10540__orders --> M10540__queues
    M10540__objects --> M10540__queues
    M10540__queues --> M10540__send
    M10540__handle --> M10540__send
    M10540__send --> M10540__decode
    M10540__handle --> M10540__monitor
    M10540__send --> M10540__monitor
    M10540__handle -.-> M10540__assets
    M10540__assets --> M10540__objects
    M10540__orders --> M10540__assets
```

<!-- /made:blocks -->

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
asks for their objects. In the XTM: NMOS → MOS. The number is the lower MOS port.

Profiles 0 to 5 and 7, from the MOS 4.0 and 2.8.5 documents (no code of another MOS library is used):

| Profile | Messages |
|---|---|
| 0 basic | heartbeat, reqMachInfo, listMachInfo, keepAlive (4.0) |
| 1 objects | mosObj, mosReqObj, mosReqAll (with its pause), mosListAll, mosAck |
| 2 running orders | roCreate, roReplace, roMetadataReplace, roDelete, roReq, roList, roReqAll, roListAll, roReadyToAir, roElementStat, roAck, roElementAction (INSERT, REPLACE, MOVE, DELETE, SWAP of stories and items), and the 2.8 single-purpose roStory… / roItem… messages, which 4.0 still accepts |
| 3 search and creation | mosObjCreate, mosReqObjAction (NEW, UPDATE, DELETE), mosItemReplace, mosReqSearchableSchema, mosListSearchableSchema, mosReqObjList (general search and simple searchField paths), mosObjList |
| 4 story bodies | roStorySend |
| 5 item control | roCtrl (READY, EXECUTE, PAUSE, STOP, SIGNAL at the order, story or item), roItemCue |
| 6 redirection | not announced (`NO` in listMachInfo). Copies of some objects work: see "Redirection" |
| 7 story editing by the MOS | roReqStoryAction (NEW, UPDATE, DELETE, MOVE), passed on to every device the order went to |

Recordings of the Tap in a rundown: see "A recording in a rundown" below.

Redirection (a part of profile 6). The Tap does not announce profile 6. MOS 4.0, 2.7 asks for "automated transfer of objects
between machines of the same family". The Tap copies only from the machine that sent the running order, which is the newsroom
system: an item that names an object on another Tap is not copied. The recordings of the Tap have no `<objPaths>` either.
What works:

- An item of a running order can name an object that another machine holds, with an `http://` `<objPath>`.
- The Tap copies the file only from the machine that sent the running order. It does not take local paths.
- The copy goes into the media folder. The Tap keeps it as one of its own objects.
- A copy is finished only when all of it came. When the answer ends before its announced length, or more comes, the Tap
  removes the part that it wrote, and the transfer is `failed` with the reason. An answer that announces no length is
  kept with `length_checked: false`: a dropped connection cannot be told from the end.
- A copy never replaces a file. When another file has its name, the copy becomes `<name>-2`. When a file in the folder
  has the same bytes already (a copy after a restart), that file is used.
- Limits: 4 GiB for each file, 4 copies at a time, 256 copies kept.
- The media folder has a quota: 16 GiB (`WBS_MOS_MEDIA_QUOTA`). All files in the folder count. The Tap refuses a
  copy that does not fit and removes the part that it wrote. The Tap does not delete files: to make room, delete
  files from the folder.
- A file is never held whole in memory. The Tap streams it to the disk and from the disk.
- The Tap serves its own files as `GET /mos/media/<file>` on the WebSocket port. An object made with a `file` field
  carries that `<objPaths>`.
- The media files and the WebSocket check the Host and the Origin, as the other module ports of the Tap do.

Objects that MOS devices tell of (kept in memory, until the Tap stops):

- From one device: at most 4096 objects and 16 MiB. From all devices together: at most 16384 objects and 64 MiB.
- An object that does not fit is refused with a `NACK` (mosAck). A newer copy of a kept object is taken when it fits.
- To free the room of a device, remove its peer.

The wire:

- MOS 2.8.5 on TCP: lower port 10540, upper 10541, query 10542 (`WBS_MOS_LOWER`, `WBS_MOS_UPPER`, `WBS_MOS_QUERY`). The
  text is UCS-2 high byte first, as the spec says; a connection that speaks UTF-8 or the low byte first is answered in
  its own encoding.
- A TCP (Transmission Control Protocol) connection starts with `<`. A byte order mark and white space can come before
  it. The Tap closes a connection that starts with other text, for example an HTTP (Hypertext Transfer Protocol) request
  that a web page sends to these ports.
- MOS 4.0 on a WebSocket: `ws://<host>:10543/mos/Communication?mosID=…&ncsID=…&channel=mom|ro|aux` (`WBS_MOS_WEBSOCKET`),
  passive mode (`passive=true`) both ways, and keepAlive on a quiet link.
- One message at a time on each port of each peer: the next goes when the last is answered. No answer in 10 s: the
  connection is made again and the message sent again with the same messageID, three times. A message sent again is
  answered again and not done twice. The last messageID outlives a restart.
- Every port listens on this computer only, unless the install profile opens it to the network (`linux/tap-ports.tsv`,
  `WBS_MOS_LIVE=1`).

The messages that mean something (not heartbeats or plain ACKs) also go on the XTM's loudness timeline
(`GET /api/mos/timeline`).

## Manual

<!-- made:manual -->
The same manual is in the console: put the pointer on the module and press **?**.

- M10540 MOS Link
- M10540 MOS Running Orders
- M10540 MOS Objects
- M10540 MOS Monitor

### M10540 MOS Link

#### What it is for

The MOS Link connects the Audio Tap to a newsroom system. MOS (Media Object Server protocol) lets a newsroom and a media machine exchange rundowns and objects. Set up this module first.

#### How it works

The Tap has two names: a MOS ID as a media device and an NCS ID (newsroom computer system) as a newsroom. The other machine is a peer. You add a peer with its address and its name. The Tap then speaks to it on three TCP ports or on one WebSocket port. A heartbeat goes to each peer every 30 s. A machine that calls the Tap by itself also comes into the list.

#### On the face

| No. | Control | What it does |
|---|---|---|
| 1 | **MOS ID** | Holds the name of the Tap as a media device. |
| 2 | **NCS ID** | Holds the name of the Tap as a newsroom system. |
| 3 | **KEEP IDS** | Saves the two names. |
| 4 | **Port line** | Shows the ports that the Tap serves: TCP 10540, 10541 and 10542, and WEBSOCKET 10543. |
| 5 | **Counters** | Count the messages: IN, OUT, NACK (refused), FAILED and BAD. |
| 6 | **PEERS** | Lists each peer with its name, its address and three lamps for the lower, upper and query ports. × takes a peer away. CALLED IN marks a peer that made the first call. |
| 7 | **HOST** | Holds the network address of a new peer. |
| 8 | **ITS ID** | Holds the MOS ID or the NCS ID of the new peer. |
| 9 | **IT IS** | Selects what the peer is: A MOS DEVICE or A NEWSROOM (NCS). |
| 10 | **4.0 WEBSOCKET PORT** | Holds the WebSocket port of a peer that uses MOS 4.0. Leave it empty for TCP. |
| 11 | **ADD** | Adds the peer. |
| 12 | **Event lines** | Show the last six events of the links. |

#### How to connect a newsroom system

1. Agree on the names with the person who runs the newsroom system.
2. Type MOS ID and NCS ID.
3. Push KEEP IDS.
4. Type the address of the newsroom system at HOST.
5. Type its name at ITS ID.
6. Pick A NEWSROOM (NCS) at IT IS.
7. Push ADD.

**Result:** The newsroom system is under PEERS and the IN and OUT counters go up.

#### How to find out why a peer does not answer

1. Look at the three lamps of the peer.
2. Read the event lines.
3. Compare the names on the two machines, letter by letter.
4. Go to the MOS Monitor and read the last messages.

**Result:** You know if the fault is the network, a name or a refused message.

#### If something is wrong

| What you see or hear | Why | What to do |
|---|---|---|
| Nothing comes into the list after ADD. | HOST or ITS ID is empty. The module RUNNING ORDERS shows the message HOST AND ITS ID FIRST. | Type the two fields and push ADD again. |
| The port line shows NOT SERVED. | The Audio Tap could not open a port, often because another program uses it. | Stop the other MOS program on this computer. Then start the Audio Tap again. |
| NACK goes up. | One side refuses messages, often because a name is wrong. | Compare the MOS ID and the NCS ID on the two machines. |
| A screen shows NO TAP. | The Audio Tap does not run on this computer. | Start the Ward-Beck Audio Tap. |

### M10540 MOS Running Orders

#### What it is for

This module shows the rundowns that newsrooms send, and the orders that the Tap has itself. Use it to follow a show and to give play commands to a MOS device.

#### How it works

A running order has stories, and a story has items. An item is one object to play, for example a clip. You pick an order in one of the two lists and see its stories, its items and their status. The keys CUE, READY, PLAY and STOP work on one picked item of an order of the Tap. They send the command to the MOS device in TO.

#### On the face

| No. | Control | What it does |
|---|---|---|
| 1 | **FROM NEWSROOMS** | Lists the orders that newsroom systems sent. |
| 2 | **THE TAP'S OWN** | Lists the orders that the Tap made. |
| 3 | **NEW ORDER ID** | Holds the name of a new order. Leave it empty for RO and a number. |
| 4 | **TO** | Selects the MOS device that gets the order. |
| 5 | **MAKE** | Makes a new order with one story. |
| 6 | **SEND** | Sends the picked order to the device in TO. |
| 7 | **READY** | Tells the device that the picked order is ready for air. |
| 8 | **Order view** | Shows the picked order with its stories, its items and the status of each item. Click an item to pick it. |
| 9 | **CUE** | Asks the device to prepare the picked item. |
| 10 | **READY (item)** | Asks the device to make the picked item ready to play. |
| 11 | **PLAY** | Asks the device to play the picked item. |
| 12 | **STOP** | Asks the device to stop the picked item. |
| 13 | **Result line** | Shows the answer to the last key. |

#### How to follow the rundown of a newsroom

1. Connect the newsroom system at MOS LINK.
2. Look at FROM NEWSROOMS.
3. Click the running order of your show.
4. Read the stories, the items and their status.

**Result:** The view changes when the newsroom changes the rundown.

#### How to make an order and send it to a device

1. Type a name at NEW ORDER ID.
2. Push MAKE.
3. Click the new order under THE TAP'S OWN.
4. Pick the device at TO.
5. Push SEND.
6. Read the result line.

**Result:** The device has the order. It has one story and no items.

#### How to play an item on a device

1. Click an order of the Tap that has items.
2. Pick the device at TO.
3. Click the item.
4. Push CUE.
5. Push PLAY at the correct time.
6. Push STOP to end it.

**Result:** The status beside the item follows the device.

#### If something is wrong

| What you see or hear | Why | What to do |
|---|---|---|
| You cannot pick an item in an order that you made here. | MAKE gives an order with one story and no items. | Use a running order that has items, or ask the engineer to add items through the interface of the Tap. |
| TO is empty. | No peer is A MOS DEVICE. | Add the device at MOS LINK and pick A MOS DEVICE at IT IS. |
| The play keys do nothing on an order of a newsroom. | The keys work only on an order of the Tap. | Play that order from the newsroom system. |
| A screen shows NO TAP. | The Audio Tap does not run on this computer. | Start the Ward-Beck Audio Tap. |

### M10540 MOS Objects

#### What it is for

This module shows media objects: those of the Tap, and those of other MOS devices. Use it to offer an object to the newsroom and to look for a clip on a device.

#### How it works

An object is a description of a clip, a sound or a picture. It has a slug, which is its short title, and a type. When you make an object, the Tap tells each newsroom system. To see the objects of a device, you ask the device. The answer comes into the list, 200 objects at most.

#### On the face

| No. | Control | What it does |
|---|---|---|
| 1 | **THE TAP'S OWN** | Lists the objects of the Tap. × takes an object away, and the newsrooms are told. |
| 2 | **SLUG** | Holds the short title of a new object. |
| 3 | **TYPE** | Selects AUDIO, VIDEO, STILL or OTHER. |
| 4 | **MAKE** | Makes the object and tells each newsroom system. |
| 5 | **COPIED HERE** | Lists the media files that the Tap copied to this computer. |
| 6 | **FROM MOS DEVICES** | Lists the first 200 objects that devices sent. |
| 7 | **ASK** | Selects the device that you ask. |
| 8 | **SEARCH** | Holds the words that FIND looks for. |
| 9 | **ALL** | Asks the device for all its objects. |
| 10 | **FIND** | Asks the device for the objects that have the words of SEARCH. |
| 11 | **INFO** | Asks the device what machine it is. |

#### How to offer an object to the newsroom

1. Type a short title at SLUG.
2. Pick the type at TYPE.
3. Push MAKE.

**Result:** The object is under THE TAP'S OWN, and each connected newsroom system gets it.

#### How to find a clip on a device

1. Pick the device at ASK.
2. Type a word of the title at SEARCH.
3. Push FIND.
4. Read the list FROM MOS DEVICES.

**Result:** The list shows the objects that the device found.

#### If something is wrong

| What you see or hear | Why | What to do |
|---|---|---|
| ASK has no device. | No peer is A MOS DEVICE. | Add the device at MOS LINK. |
| FIND gives nothing, but ALL gives a list. | Some devices have no search. | Push ALL and look through the list. |
| A clip is not in the list. | The list shows 200 objects at most. | Use SEARCH and FIND with more exact words. |
| A screen shows NO TAP. | The Audio Tap does not run on this computer. | Start the Ward-Beck Audio Tap. |

### M10540 MOS Monitor

#### What it is for

The MOS Monitor shows each message between the Tap and its peers. Use it when a rundown or an object does not arrive.

#### How it works

Each line is one message with its time, its direction, its kind, the peer and what the Tap did with it. A bad message has a mark. A click on a line shows the whole message. The list keeps the last five minutes, 400 lines at most.

#### On the face

| No. | Control | What it does |
|---|---|---|
| 1 | **PAUSE** | Stops the list so that you can read. Push it again to go on. |
| 2 | **CLEAR** | Empties the list. |
| 3 | **Message list** | Shows the messages. IN came to the Tap and OUT left it. Click a line to read it. |
| 4 | **Whole message** | Shows the text of the picked message. |

#### How to find a refused message

1. Push CLEAR.
2. Do the action that fails.
3. Push PAUSE.
4. Look for a line with a mark.
5. Click the line and read the whole message.
6. Push PAUSE again.

**Result:** You see which message fails and what the Tap answered.

#### If something is wrong

| What you see or hear | Why | What to do |
|---|---|---|
| The list does not move. | PAUSE is on, or no peer is connected. | Push PAUSE. Then look at PEERS on the MOS Link. |
| An old message is gone. | The list keeps five minutes only. | Do the action again and push PAUSE at once. |
<!-- /made:manual -->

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

## Ins and outs

<!-- made:io -->
M10540: in: data only, no audio; out: data only, no audio.

M10540: in: data only, no audio; out: nothing.
<!-- /made:io -->

## API

```
GET  /api/mos                     settings, ports, peers with their links, running orders and objects of both sides, counts, events
GET  /api/mos?order=<roID>[&ncs=<ncsID>]   one running order whole
GET  /api/mos/monitor?since=n     every message in and out, five minutes
GET  /api/mos/timeline?since=ms   the marks of the loudness timeline
GET  /api/mos/assets              the recordings and clips that are offered, the lines that have them, and what waits for a person
POST /api/mos/assets              {"action": "publish" | "withdraw" | "player" | "cue" | "play" | "pause" | "stop" | "confirm" | "refuse", …}
POST /api/mos                     {"settings"} | {"peer"} | {"remove_peer"} | {"send": {peer, xml}} | {"request": {peer, kind, …}}
                                  | {"order"} | {"order_send"} | {"control"} | {"object"} | {"remove_object"} | {"status"}
POST /api/mos/monitor             {"pause": true|false} | {"clear": true}
```

The `POST /api/mos` bodies. Send one key in each body; `settings`, `peer` and `remove_peer` can be together.

| Body | Fields |
|---|---|
| `{"settings"}` | `mos_id`, `ncs_id` (max. 128 characters each) |
| `{"peer"}` | `name`, `host`, `role` (`"ncs"` or `"mos"`), `id`, `lower`, `upper`, `query`, `websocket` (0: TCP), `heartbeat_seconds` (30; 0: none). `host` and `id` are necessary. |
| `{"remove_peer"}` | the name of the peer |
| `{"send"}` | `peer`, `xml` (a message body, or a whole `<mos>` message) |
| `{"request"}` | `peer`, `kind`: `heartbeat`, `keepAlive`, `reqMachInfo`, `mosReqAll`, `mosReqObj`, `roReq`, `roReqAll`, `mosReqObjList`, `mosReqSearchableSchema`, `mosObjCreate`, `mosReqObjAction`, `roReadyToAir`, and the fields of that message |
| `{"order"}` | `roID`, `slug`, `channel`, `start`, `duration`, `stories` (or `xml`); `peer` also sends a new order |
| `{"order_send"}` | `roID`, `peer`, `kind`: `create` (default), `replace`, `delete`, `ready`, `not ready`, `metadata`, `list` |
| `{"control"}` | `peer`, `roID`, `storyID`, `itemID`, `command`: `CUE`, `READY`, `EXECUTE`, `PAUSE`, `STOP`, `SIGNAL` |
| `{"object"}` | `objID`, `slug`, `type`, `tb`, `dur`, `group`, `abstract`, `description`, `air`, `file` (or `xml`) |
| `{"remove_object"}` | the `objID` |
| `{"status"}` | `ncs`, `roID`, `storyID`, `itemID`, `objID`, `channel`, `status` (default `PLAY`) |

### A recording in a rundown

A finished recording or a virtual clip becomes a MOS object. A reporter puts the object on a line of the rundown, and a
person at the Tap cues and plays that line. The code is in [rust/src/assets](rust/src/assets/mod.rs), which has every field.

- The `objID` is the UUID (Universally Unique Identifier) of the recording or the clip, so it stays after a restart.
- The title, the length and the sample rate come from the asset catalogue of the Tap. The name of a clip comes from its record.
  No path goes out, and no name of a person that the catalogue holds back.
- A recording with no main title, no length or no checksum (it is not finished) is refused with the reason.
- When the title in the catalogue changes, publish again: the newsroom systems get the new one.
- A newsroom system cannot change or delete such an object.
- The line can play a part: `itemEdStart` and `itemEdDur`, in samples of the object.

| `POST /api/mos/assets` | Does |
|---|---|
| `{"action": "publish", "uuid"}` or `{"action": "publish", "clip", "clips"?}` | Offers the recording, or the clip by its record (`clips`: the records of the clips in it) |
| `{"action": "withdraw", "uuid"}` | Takes the offer back (`DELETED`). The recording stays |
| `{"action": "player", "player": 1}` | The player of recordings that the lines use. `null` (the default): none, and a cue is refused |
| `{"action": "cue", "ncs"?, "roID", "storyID", "itemID"}` | Loads the line. Without `ncs`: a running order of the Tap |
| `{"action": "play", …, "arm": true}` | Plays the line; `pause` and `stop` have the same fields |
| `{"action": "confirm", "identifier", "arm"?}`, `{"action": "refuse", "identifier"}` | Decides about a request that is held |

**Nothing from outside goes on air by itself.** `roItemCue` and `roCtrl` (READY, EXECUTE, PAUSE, STOP) for such a line are held
until a person confirms them: at most 8 at one time, for 5 minutes. All but a cue need `"arm": true`. `roItemCue` is a
notification and is answered `OK`. A held `roCtrl` is answered `held: a person at the Tap confirms EXECUTE`, because it was not
carried out. When the line is ready, plays or stops, the newsroom system gets `roElementStat` (READY, PLAY, STOP).

The player is `/api/recording-player` of the Audio Tap ([rust/src/assets/player.rs](rust/src/assets/player.rs)). Without it, a cue
is refused with the reason. The tests use a stand-in for the newsroom system; no real one was tried.

Settings in the environment of the Tap:

| Variable | Default | Meaning |
|---|---|---|
| `WBS_MOS_LOWER`, `WBS_MOS_UPPER`, `WBS_MOS_QUERY` | 10540, 10541, 10542 | The TCP (Transmission Control Protocol) ports |
| `WBS_MOS_WEBSOCKET` | 10543 | The MOS 4.0 WebSocket port |
| `WBS_MOS_LIVE` | not set | `1` opens the ports to the network |
| `WBS_MOS_FILE` | `mos.json` beside the Tap log | The saved settings, peers, objects and running orders |
| `WBS_MOS_MEDIA` | `mos-media` beside the Tap log | The media folder |
| `WBS_MOS_MEDIA_QUOTA` | `17179869184` (16 GiB) | The most bytes that the media folder holds |
| `WBS_MOS_MEDIA_BASE` | `http://<host>.local:<WebSocket port>/mos/media/` | The address that other machines copy the Tap's files from |

`rust/src/lib.rs` says each field. `cargo test -p wbs-mos` runs the Tap as a newsroom system against itself as a MOS
device over real sockets, TCP and WebSocket.

## Hooks and handles

<!-- made:hooks -->
### DSP and engine

Crate [`wbs-mos`](https://github.com/WardBeckSystems/M10540-MOS.WBSps.ca/tree/main/rust/src)

<details>
<summary>129 public items</summary>

| Public item | What it does |
|---|---|
| `const PROFILES: [u8; 7] = [0, 1, 2, 3, 4, 5, 7]` (`handle`) | The profiles that the Tap announces (MOS 4.0: 0 basic, 1 objects, 2 running orders, 3 object search and creation, 4 story bodies, 5 item control, 7 story editing by the MOS). |
| `struct Origin` (`handle`) | Where a message came from: the socket and the port, and the address of the other end. |
| `fn side_of(message: &Message) -> (Role, String)` (`handle`) | Which of its two machines the Tap is for this message, and the ID of the other end. |
| `fn peer_name(role: Role, identifier: &str, address: &str) -> String` (`handle`) | Gives the name of the peer with this role and ID, and makes a found peer (at the address it called from) when there is none. |
| `fn receive(origin: &Origin, message: &Message) -> Vec<Message>` (`handle`) | Takes one message that came in and gives what goes back on its socket. |
| `fn machine_information(role: Role) -> Element` (`handle`) | listMachInfo of the Tap: the machine, and the profiles it does as this role. |
| `fn create_object(fields: &Element, update: Option<&str>) -> Result<Element, String>` (`handle`) | Makes (or, with `update`, changes) one of the Tap's objects from the fields given, and keeps it. |
| `fn search(request: &Element) -> Element` (`handle`) | The search of profile 3 (mosReqObjList): the general search's words, and each searchField of the form /mosObj/&lt;field>[contains(…,'value')] or […='value'] … |
| `fn send_to(peer: &str, body: Element) -> Result<i64, String>` (`handle`) | Sends a body to a peer, in the envelope of the Tap's role to it, with the next messageID. |
| `fn send_raw(peer: &str, text: &str) -> Result<i64, String>` (`handle`) | POST {"send": {peer, xml}}: a body (wrapped and numbered here) or a whole &lt;mos> message (sent as it is). |
| `fn request(ask: &Value) -> Result<i64, String>` (`handle`) | POST {"request": {peer, kind, …}}: one of the Tap's requests, built from its fields. |
| `fn make_order(value: &Value) -> Result<Value, String>` (`handle`) | POST {"order": …}: makes or changes one of the Tap's own running orders. - {"xml": "&lt;roCreate>…"} or "&lt;roReplace>…": the whole order. - {"xml" … |
| `fn send_order(value: &Value) -> Result<Value, String>` (`handle`) | POST {"order_send": {roID, peer, kind}}: kind "create" (roCreate, the default), "replace", "delete", "ready" (roReadyToAir READY), "not ready", "metadata" … |
| `fn send_control(value: &Value) -> Result<Value, String>` (`handle`) | POST {"control": {peer, roID, storyID, itemID, command}}: roCtrl (READY, EXECUTE, PAUSE, STOP, SIGNAL) at the level the IDs give; command "CUE" sends roItemCue … |
| `fn send_status(value: &Value) -> Result<Value, String>` (`handle`) | POST {"status": {ncs, roID, storyID, itemID, objID, channel, status}}: the Tap, as a MOS device, tells an NCS the status of an item (or a story, or the order … |
| `fn make_object(value: &Value) -> Result<Value, String>` (`handle`) | POST {"object": {…}}: makes or changes one of the Tap's objects ({"xml": "&lt;mosObj>…"} or {objID?, slug, type, `tb`, `dur`, group, abstract, description … |
| `fn remove_object(object_id: &str) -> Result<Value, String>` (`handle`) | POST {"remove_object": objID}: deletes one of the Tap's objects and tells each NCS (status DELETED). |
| `fn port_for(body: &Element) -> Port` (`handle`) | The port a body goes on. |
| `const ANSWER_SECONDS: u64 = 10` (`link`) | How long a sent message waits for its answer. |
| `const TRIES: u32 = 3` (`link`) | How many times a message goes before the Tap gives up on it. |
| `struct Queue` (`link`) | The Tap's messages waiting for one peer and port. |
| `fn send(peer: &str, message: Message) -> Result<(), String>` (`link`) | Queues a message for a peer on the port of its kind. |
| `fn peers_changed()` (`link`) | The peers changed: queues of removed peers end; peers with a heartbeat get their queues (and threads) now. |
| `fn serving() -> Vec<(String, bool)>` (`link`) | (what, serving) of each listener. |
| `fn links() -> BTreeMap<String, Value>` (`link`) | The links of each peer for the face: each port's state and counts. |
| `fn start()` (`link`) | Starts the listeners and the queues of the saved peers. |
| `enum Port` (`message`) | A port of MOS. |
| `const ALL: [Port; 3] = [Port::Lower, Port::Upper, Port::Query]` (`message`, `Port`) | – |
| `fn default_number(self) -> u16` (`message`, `Port`) | The specification's default number. |
| `fn name(self) -> &'static str` (`message`, `Port`) | The name used in the API (Application Programming Interface), the settings and the face. |
| `fn channel(self) -> &'static str` (`message`, `Port`) | The MOS 4.0 WebSocket channel of this port ("mom", "ro", "aux"). |
| `fn from_name(name: &str) -> Option<Port>` (`message`, `Port`) | – |
| `fn port_of(kind: &str) -> Port` (`message`) | Gives the port a message of this kind travels on. |
| `fn is_answer(kind: &str) -> bool` (`message`) | True for the kinds that answer another message (a sender waits for one of these, and they are never answered). |
| `struct Message` (`message`) | One message: the envelope's identifiers and its body. |
| `fn new(mos_id: &str, newsroom_id: &str, message_id: Option<i64>, body: Element) -> Self` (`message`, `Message`) | – |
| `fn kind(&self) -> &str` (`message`, `Message`) | The kind: the name of the body. |
| `fn parse(text: &str) -> Result<Message, String>` (`message`, `Message`) | Reads a message from its XML text. |
| `fn to_xml(&self) -> String` (`message`, `Message`) | Writes the message as XML text: the envelope in the specification's order, then the body. |
| `fn now_text() -> String` (`message`) | Gives now in the specification's time format, in universal time: year-month-dayThours:minutes:seconds,dddZ. |
| `fn time_text(seconds_since_1970: f64) -> String` (`message`) | Gives a moment (seconds since 1970, universal time) in the specification's format. |
| `fn parse_time(text: &str) -> Option<f64>` (`message`) | Reads a time in the specification's format (year-month-day'T'hours:minutes:seconds[,ddd][Z \| ±hours:minutes], a "." for the "," too) into seconds since 1970 … |
| `fn duration_seconds(samples: &str, time_base: &str) -> Option<f64>` (`message`) | Gives a duration in seconds from a MOS duration: objDur samples at objTB samples a second. |
| `fn plug()` | Plug MOS into the host. |
| `struct RunningOrder` (`running`) | One running order. |
| `fn from_message(body: &Element) -> Result<RunningOrder, String>` (`running`, `RunningOrder`) | A running order from roCreate or roReplace (or roList): its fields, then its stories. |
| `fn id(&self) -> String` (`running`, `RunningOrder`) | Its roID. |
| `fn slug(&self) -> String` (`running`, `RunningOrder`) | Its roSlug. |
| `fn replace_metadata(&mut self, body: &Element)` (`running`, `RunningOrder`) | Replaces the fields (roMetadataReplace), keeping the stories. |
| `fn to_message(&self, name: &str) -> Element` (`running`, `RunningOrder`) | The order as roList (or as the body of roCreate / roReplace when `name` says so). |
| `fn summary(&self) -> Element` (`running`, `RunningOrder`) | The order as roListAll's `<ro>`: the fields only. |
| `fn insert_stories(&mut self, before: Option<&str>, stories: Vec<Element>) -> Result<(), String>` (`running`, `RunningOrder`) | Inserts stories before `before` ("" or None: at the end). |
| `fn replace_story(&mut self, identifier: &str, stories: Vec<Element>) -> Result<(), String>` (`running`, `RunningOrder`) | Replaces one story with others. |
| `fn move_stories(&mut self, identifiers: &[String], before: Option<&str>) -> Result<(), String>` (`running`, `RunningOrder`) | Moves stories, in the order given, before `before` ("" or None: to the end). |
| `fn delete_stories(&mut self, identifiers: &[String]) -> Result<(), String>` (`running`, `RunningOrder`) | Deletes stories. |
| `fn swap_stories(&mut self, first: &str, second: &str) -> Result<(), String>` (`running`, `RunningOrder`) | Swaps two stories. |
| `fn insert_items(&mut self, story: &str, before: Option<&str>, new_items: Vec<Element>) -> Result<(), String>` (`running`, `RunningOrder`) | Inserts items into a story before `before` ("" or None: at the end). |
| `fn replace_item(&mut self, story: &str, identifier: &str, new_items: Vec<Element>) -> Result<(), String>` (`running`, `RunningOrder`) | Replaces one item of a story with others. |
| `fn move_items(&mut self, story: &str, identifiers: &[String], before: Option<&str>) -> Result<(), String>` (`running`, `RunningOrder`) | Moves items of a story, in the order given, before `before` ("" or None: to the end). |
| `fn delete_items(&mut self, story: &str, identifiers: &[String]) -> Result<(), String>` (`running`, `RunningOrder`) | Deletes items of a story. |
| `fn swap_items(&mut self, story: &str, first: &str, second: &str) -> Result<(), String>` (`running`, `RunningOrder`) | Swaps two items of a story. |
| `fn element_action(&mut self, body: &Element) -> Result<(), String>` (`running`, `RunningOrder`) | Applies roElementAction. |
| `fn legacy_action(&mut self, body: &Element) -> Result<(), String>` (`running`, `RunningOrder`) | Applies one of the single-purpose story and item messages of MOS 2.8 (4.0 never sends them, but takes them). |
| `fn item_replace(&mut self, story: &str, item: Element) -> Result<(), String>` (`running`, `RunningOrder`) | Applies mosItemReplace: the item of that ID in that story, replaced whole (as the specification says). |
| `fn set_status(&mut self, body: &Element)` (`running`, `RunningOrder`) | Keeps a status from roElementStat (element `RO`, `STORY` or `ITEM`). |
| `fn to_json(&self) -> Value` (`running`, `RunningOrder`) | The order for the face: its fields, its stories with their items, the statuses and the bodies sent. |
| `fn media_folder() -> PathBuf` (`transfer`) | The media folder, made when missing. |
| `fn safe_name(name: &str) -> Option<String>` (`transfer`) | Gives a file name that is safe in the media folder (letters, digits, '.', '-', '_'; no leading '.'), or None. |
| `fn fully_qualified(identifier: &str) -> Option<(String, String)>` (`transfer`) | Gives (family, machine) of a fully qualified MOS ID, or None when the ID is not one. |
| `fn media_base() -> String` (`transfer`) | The address the other machines fetch the Tap's files from (WBS_MOS_MEDIA_BASE, else http://&lt;host>.local:&lt;WebSocket port>/mos/media/). |
| `fn own_paths(file: &str) -> Element` (`transfer`) | The `<objPaths>` of one of the Tap's files. |
| `fn serve(mut stream: TcpStream, request_path: &str, allowed: bool)` (`transfer`) | Answers a plain HTTP GET of a media file on the WebSocket port (the request line already read). |
| `fn fetch_into(path: &str, sender: &str, destination: &std::path::Path) -> Result<Fetched, String>` (`transfer`) | Copies a file of `<objPath>` into `destination`: http:// only, and only from `sender` (the address of the peer that sent the running order), streamed to the … |
| `fn follow(items: Vec<Element>, sender: &str)` (`transfer`) | Copies each item of a running order whose object another machine holds (once each). |
| `const MESSAGE_LIMIT: usize = 8 * 1024 * 1024` (`wire`) | The longest message read, in characters. |
| `enum Encoding` (`wire`) | A connection's text encoding. |
| `fn name(self) -> &'static str` (`wire`, `Encoding`) | The name the face shows. |
| `fn encode(self, text: &str) -> Vec<u8>` (`wire`, `Encoding`) | Gives the bytes of `text` in this encoding. |
| `fn sniff(bytes: &[u8]) -> Option<Encoding>` (`wire`, `Encoding`) | Guesses the encoding from the first bytes of a connection, or None until there are two. |
| `struct Decoder` (`wire`) | Splits the bytes of one connection into whole messages. |
| `fn with_encoding(encoding: Encoding) -> Self` (`wire`, `Decoder`) | A decoder that knows the encoding already (a WebSocket's text frames are UTF-8). |
| `fn encoding(&self) -> Option<Encoding>` (`wire`, `Decoder`) | The encoding found, once the first bytes came. |
| `fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, String>` (`wire`, `Decoder`) | Takes bytes from the socket and gives the messages that are now whole (their text, "&lt;mos" … "&lt;/mos>"). |
| `const DEPTH_LIMIT: usize = 64` (`xml`) | The deepest nesting read. |
| `enum Content` (`xml`) | One piece of an element's content. |
| `struct Element` (`xml`) | An element: its name, its attributes in order, and its content in order. |
| `fn new(name: &str) -> Self` (`xml`, `Element`) | An element with no attribute and no content. |
| `fn text_element(name: &str, text: &str) -> Self` (`xml`, `Element`) | An element that holds only `text`. |
| `fn with(mut self, child: Element) -> Self` (`xml`, `Element`) | Adds a child element and gives self back. |
| `fn with_text(self, name: &str, text: &str) -> Self` (`xml`, `Element`) | Adds a child that holds only `text`. |
| `fn with_optional(self, name: &str, text: Option<&str>) -> Self` (`xml`, `Element`) | Adds a child that holds `text`, only when there is some. |
| `fn with_attribute(mut self, name: &str, value: &str) -> Self` (`xml`, `Element`) | Adds an attribute. |
| `fn push(&mut self, child: Element)` (`xml`, `Element`) | Adds a child element in place. |
| `fn elements(&self) -> impl Iterator<Item = &Element>` (`xml`, `Element`) | Gives the child elements, in order. |
| `fn child(&self, name: &str) -> Option<&Element>` (`xml`, `Element`) | Gives the first child element of this name. |
| `fn children_named<'element>(&'element self, name: &'element str) -> impl Iterator<Item = &'element Element> + 'element` (`xml`, `Element`) | Gives every child element of this name. |
| `fn text_of(&self, name: &str) -> String` (`xml`, `Element`) | Gives the text of the first child of this name, trimmed ("" when there is none). |
| `fn optional_text(&self, name: &str) -> Option<String>` (`xml`, `Element`) | Gives the text of the first child of this name, trimmed, or None when that child is missing or empty. |
| `fn text(&self) -> String` (`xml`, `Element`) | Gives all the text inside this element (its own and its descendants'), trimmed. |
| `fn attribute(&self, name: &str) -> Option<&str>` (`xml`, `Element`) | Gives an attribute's value. |
| `fn set_text(&mut self, name: &str, text: &str)` (`xml`, `Element`) | Replaces the text of the first child of this name, or adds that child. |
| `fn take_children(&mut self, name: &str) -> Vec<Element>` (`xml`, `Element`) | Takes out every child element of this name and gives them. |
| `fn to_xml(&self) -> String` (`xml`, `Element`) | Writes the element as XML text. |
| `fn to_pretty_xml(&self) -> String` (`xml`, `Element`) | Writes the element with line breaks and tabs between elements (the specification invites them, for reading). |
| `fn to_json(&self) -> Value` (`xml`, `Element`) | Gives the element as JSON (JavaScript Object Notation) for the face: an element with only text is its text; else an object of its children (a name seen twice … |
| `fn escape(text: &str, attribute: bool) -> String` (`xml`) | Escapes text for XML: & &lt; > always, and the quote in an attribute. |
| `fn parse(text: &str) -> Result<Element, String>` (`xml`) | Reads the root element of an XML document. |
| `fn unescape(raw: &str) -> String` (`xml`) | Replaces the named entities and character references. |
| `fn listen_port(port: Port) -> u16` | The number of each TCP port the Tap listens on. |
| `fn websocket_port() -> u16` | The port of the MOS 4.0 WebSocket. |
| `enum Role` | What a peer is to the Tap. |
| `fn name(self) -> &'static str` (`Role`) | – |
| `struct Peer` | One machine the Tap talks MOS with. |
| `fn port_number(&self, port: Port) -> u16` (`Peer`) | The port number of a MOS port on this peer. |
| `fn envelope(&self, settings: &Settings) -> (String, String)` (`Peer`) | The envelope's IDs for a message to this peer: (mosID, ncsID). |
| `struct Settings` | The settings. |
| `fn save(&self)` (`State`) | Writes mos.json. |
| `fn message_id(&mut self) -> i64` (`State`) | Gives the next message ID (1 … 2 147 483 647, then 1 again). |
| `fn count(&mut self, what: &'static str)` (`State`) | Counts one of something (in, out, bad, nack …). |
| `fn peer(&self, name: &str) -> Option<&Peer>` (`State`) | The peer of this name. |
| `fn peer_by_id(&self, role: Role, identifier: &str) -> Option<&Peer>` (`State`) | The peer that has this MOS ID or NCS ID in this role. |
| `fn started(&self) -> f64` (`State`) | The seconds since the Tap started MOS. |
| `fn timeline(query: &str) -> Value` | GET /api/mos/timeline?since=ms: the marks after `since` (Tap clock, milliseconds), and the Tap's clock now. |
| `fn start()` | Starts the listeners and the senders of the saved peers. |
| `fn devices() -> Vec<wbs_plugin::Device>` | The devices for GET /api/plugins: the MOS device side and the NCS side. |
| `fn status(query: &str) -> Value` | GET /api/mos |
| `fn monitor(query: &str) -> Value` | GET /api/mos/monitor?since=n |
| `fn post_monitor(request: &Map<String, Value>) -> Result<Value, String>` | POST /api/mos/monitor |
| `fn post(request: &Map<String, Value>) -> Result<Value, String>` | POST /api/mos |

</details>

### Face

| Export | File | What it is |
|---|---|---|
| `class MosView` | [web/index.ts](web/index.ts) | The MOS LINK, RUNNING ORDERS, OBJECTS and MONITOR modules. |

`data-*` handles (the code looks for them): `data-mos`, `data-mos-control`, `data-mos-controls`, `data-mos-copies`, `data-mos-counts`, `data-mos-device-orders`, `data-mos-drop`, `data-mos-drop-object`, `data-mos-item`, `data-mos-log`, `data-mos-ncs`, `data-mos-order`, `data-mos-order-head`, `data-mos-order-said`, `data-mos-own-objects`, `data-mos-own-orders`, `data-mos-peers`, `data-mos-pick`, `data-mos-row`, `data-mos-story`, `data-mos-strip`, `data-mos-their-objects`, `data-mos-where`, `data-mos-xml`, `data-options`.

`data-*` marks (the face writes them; the XTM's shell or CSS reads them): `data-rack-break`, `data-rack-group`, `data-rack-units`.
<!-- /made:hooks -->

## Build with it

<!-- made:build -->
The crate `wbs-mos` is a member of the workspace of the [Ward-Beck Audio Tap](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap), where this repo is `modules/MOS.WBSps.ca`. It builds there, not alone. Another crate of the workspace uses it with:

```toml
[dependencies]
wbs-mos = { path = "../../MOS.WBSps.ca/rust" }
```

Build and test:

```sh
git clone --recurse-submodules https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap && cd Ward-Beck-Audio-Tap
cargo test -p wbs-mos

# the face, in the XTM
git clone --recurse-submodules https://github.com/WardBeckSystems/XTM.WBSps.ca && cd XTM.WBSps.ca
npm install && npx vite
```
<!-- /made:build -->

## Reuse it

<!-- made:reuse -->
- **As a Tap plugin**: `wbs-mos` plugs into the Audio Tap. Put it in the dependencies of `host/`; the host finds its `plug()`. Leave it out, and the Tap runs without it.
- **As a face**: the XTM mounts this repo as `MOS.WBSps.ca/`. The face imports the parts that it shares (the module shell, the dot screens) from the `src/` of the XTM, so it runs inside the XTM or a page with that folder. The XTM uses it so (`src/views/discovery-view.ts`):

  ```ts
  import { MosView } from '../../MOS.WBSps.ca/web';
  ```
- **Licence**: Apache 2.0 ([LICENSE](LICENSE), [NOTICE](NOTICE)). Keep the notices. Ward-Beck Systems is a trademark; the licence does not cover the name.
<!-- /made:reuse -->

## Test

<!-- made:test -->
The tests and the procedure by hand: [TEST.md](TEST.md). From the XTM's folder:

```sh
node tools/module-test.mjs MOS.WBSps.ca
```
<!-- /made:test -->

## MIDI 2.0

The MIDI (Musical Instrument Digital Interface) 2.0 profile is a draft: [midi/README.md](midi/README.md) and
[midi/profile.json](midi/profile.json). `tools/midi2_profiles.py` writes these files. Do not edit them by hand.
The profile publishes no parameters. Control MOS with the API above.

## Install and deploy

- **Audio Tap:** this repository is the submodule `modules/MOS.WBSps.ca` of the
  [Ward-Beck Audio Tap](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap). The crate is `wbs-mos`. In the Tap's
  folder, run `git submodule update --init modules/MOS.WBSps.ca`. Then run `cargo build --release`.
- **Run from source (Linux):** run `bash linux/run.sh` in the Tap's folder.
- **Install the Tap:** obey the "Quick Start" steps in the Tap's README.
- **XTM (Ward-Beck XTM console):** this repository is the submodule `MOS.WBSps.ca`. Run `npm run build` in the XTM. The
  XTM maintainer publishes the site with `./deploy.sh`.

## Files

| File | Job |
|---|---|
| `rust/src/lib.rs` | The settings, the state, `mos.json`, `GET` and `POST` of the API |
| `rust/src/handle/mod.rs` | Which of the two machines a message is for, the retries, and the messages that both take |
| `rust/src/handle/device.rs` | The Tap as a MOS device: one handler for each message family (`device/running_orders.rs`, `device/objects.rs`) |
| `rust/src/handle/newsroom.rs` | The Tap as a newsroom system: each message from a MOS device |
| `rust/src/handle/api.rs` | What a `POST` asks to be sent or kept |
| `rust/src/link.rs` | The sockets: the listeners, and one sender for each peer and port |
| `rust/src/message.rs` | The envelope, the message kinds, their ports and the times |
| `rust/src/running.rs` | A running order and its changes |
| `rust/src/body.rs` | The body of an HTTP answer: its announced length, the pieces of a chunked one, and an early end |
| `rust/src/transfer.rs` | Profile 6: the media folder, the copies and the file server |
| `rust/src/wire.rs` | The text encodings and the message ends |
| `rust/src/xml.rs` | The XML (Extensible Markup Language) reader and writer |
| `rust/src/plugin.rs` | The plugin for the Tap host |
| `rust/src/tests.rs` | The test of the Tap against itself |
| `rust/build.rs` | Writes the endpoint catalogue of the plugin |
| `web/index.ts` | The four modules of the face |
| `web/mos.css` | The styles of the face |
| `module.json` | The card of each module |
| `test/module-test.json` | The checks of `tools/module-test.mjs` |

## Test this repository alone

A clone of this repository is enough: the shared crates come from git.

```sh
cargo test --locked --manifest-path rust/Cargo.toml
```

## Licence

Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
