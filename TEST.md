# Test: M10540 MOS

## Automated test

From a clone of this repository alone: `node test/run.mjs` (it fetches the shell that
[module-interface.json](module-interface.json) names and writes `test/results/`; the guide is "Test a module" in the XTM's
[docs/SDK.md](https://github.com/WardBeckSystems/XTM.WBSps.ca/blob/main/docs/SDK.md#test-a-module)).

Run this command in the XTM ([XTM.WBSps.ca](https://github.com/WardBeckSystems/XTM.WBSps.ca), where this repository
is a submodule):

```sh
node tools/module-test.mjs MOS.WBSps.ca
```

The command uses [test/module-test.json](test/module-test.json). It checks these items:

| Check | What it checks |
|---|---|
| Links | The links in the Markdown of this repository |
| `cargo test -p wbs-mos` | The XML reader, the encodings, the messages, the running order changes, and the Tap as a newsroom system against itself as a MOS device (TCP and WebSocket) |
| `rust/tests/newsroom.rs`, in the same command | A recording in the rundown of a stand-in newsroom system: offered, cued and played, and that nothing plays before a person confirms it |
| The XTM, headless, on NMOS → MOS and MOS 2 | The four M10540 modules |
| `GET /api/mos`, `/api/mos/monitor`, `/api/mos/timeline` (only when the Tap answers) | The keys in the JSON file |

To run only the Rust tests, run `cargo test -p wbs-mos` in the folder of the Audio Tap.

## Test by hand

Start the Audio Tap and open the XTM at NMOS → MOS. This procedure uses one Tap as both sides.

1. On MOS LINK, make sure that the module shows the TCP and WebSocket ports.
2. Add a peer: HOST `127.0.0.1`, ITS ID = the MOS ID of this Tap, IT IS `A MOS DEVICE`. Make sure that the peer shows.
3. On RUNNING ORDERS, type a NEW ORDER ID and push MAKE. Pick the peer in TO and push SEND.
4. Make sure that the order also shows under FROM NEWSROOMS.
5. On MONITOR, make sure that `roCreate` and `roAck` show. Pick a line and read the XML.
6. Drop the peer. Drop the test objects that you made.

This procedure is not tested.

Last test by hand: not recorded.

## Test this repository alone

A clone of this repository is enough: the shared crates come from git.

```sh
cargo test --locked --manifest-path rust/Cargo.toml
```
