# Block diagrams: SUB MODULE - MOS.WBSps.ca

Written from `blocks.json` by `tools/block_diagrams.py`; do not edit by hand. Solid lines: audio or data. Dotted lines: side chain or control.

## M10540 MOS Link, Running Orders, Objects and Monitor

Read from: [rust/src/lib.rs](rust/src/lib.rs), [rust/src/link.rs](rust/src/link.rs), [rust/src/wire.rs](rust/src/wire.rs), [rust/src/message.rs](rust/src/message.rs), [rust/src/handle/mod.rs](rust/src/handle/mod.rs), [rust/src/handle/api.rs](rust/src/handle/api.rs), [rust/src/handle/device.rs](rust/src/handle/device.rs), [rust/src/handle/newsroom.rs](rust/src/handle/newsroom.rs), [rust/src/received.rs](rust/src/received.rs), [rust/src/transfer.rs](rust/src/transfer.rs), [rust/src/xml.rs](rust/src/xml.rs), [rust/src/plugin.rs](rust/src/plugin.rs), [rust/src/assets/mod.rs](rust/src/assets/mod.rs)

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

| Block | Role | What it does | Parameters |
|---|---|---|---|
| LISTEN 10540-10543 | input | MOS 2.8.5 TCP 10540, 10541, 10542 and MOS 4.0 WebSocket 10543; 32 connections per listener; 127.0.0.1 unless the profile serves the network | – |
| PEER GUARD | switch | Callers must pass WBS_CONTROL_PEERS; the WebSocket also checks Origin and Host, or takes WBS_API_TOKEN | – |
| MESSAGE DECODE | processor | UCS-2 big or little endian or UTF-8, <mos> to </mos>, at most 8 Mi characters, XML depth 64 | – |
| MESSAGE HANDLER | processor | As MOS device or as NCS by message kind and IDs; a repeated messageID gets the first of 128 kept answers | – |
| RUNNING ORDERS | store | From NCSs (at most 256) and the Tap's own; stories, items, statuses; saved in mos.json | – |
| OBJECTS | store | Own mosObj objects, and device objects: 4096 and 16 MiB per device, 16 384 and 64 MiB in all | – |
| RECORDINGS IN RUNDOWNS | control | Offers finished recordings and clips as objects; holds what a newsroom asks of their lines (8, 5 minutes) until a person confirms; cues and plays with the player of recordings | – |
| MEDIA COPY | processor | Fetches item files, 4 GiB per file, 16 GiB quota, 4 at once; served at GET /mos/media/ | – |
| API /api/mos | control | POST settings, peers, orders, control, status, objects and requests; GET status and one order | – |
| SEND QUEUES | store | One per peer and port, at most 1000 messages; one unanswered at a time, 10 s wait, 3 tries | – |
| PEER SOCKETS | output | Dials TCP or WebSocket (5 s), or uses a passive peer's socket; heartbeat (default 30 s) and keepAlive 30 s | – |
| MONITOR | store | 2000 rows for 5 minutes, text to 16 KiB, /api/mos/monitor; 2000 marks on /api/mos/timeline | – |
