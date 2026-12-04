# The browser client

This folder is the page that runs oss-client in a browser: a login form, the game's canvas and the
WebTransport link that carries the game's packets. A zone hosts it as static files next to its
**WebTransport gateway**, which forwards the packets to the zone over UDP. The protocol is described in
oss-core's `docs/protocol/webtransport-gateway.md`.

```
browser (this page + oss-client as wasm) ──WebTransport── gateway ──UDP── zone
```

It needs a browser with WebTransport and either WebGPU or WebGL2: desktop Chrome, Edge or Firefox.
The game draws with WebGPU when the browser offers it and with WebGL2 otherwise. On a browser without
WebTransport or either kind of graphics, the page says what is missing and stops. Safari is not
supported. In this build, sound and pack scripts (Luau) are
not available: packs load without their scripts and the packs panel says why.

## Build

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <the wasm-bindgen version in Cargo.lock>
web/build.sh <out>
```

`build.sh` builds the game in release mode without the `scripts` feature, runs wasm-bindgen
(`--target web`) on it, and fills `<out>` with:

| File | What |
|---|---|
| `index.html`, `play.mjs`, `play.css`, `setup.mjs`, `transport.mjs` | the page |
| `pkg/oss_client.js`, `pkg/oss_client_bg.wasm` | the game; the classic graphics are built into it |
| `config.json` | copied from `config.example.json` only if `<out>` has none, since it is the operator's file |
| `build.json` | the source commit (the page links to it, for the GPL source offer) and the wasm's size |
| `LICENSE.txt`, `ASSETS.md` | the licence, and where the graphics come from |

## Configure

`config.json`, beside `index.html`:

| Key | Meaning |
|---|---|
| `name`, `blurb` | the zone's name and one line under it on the login form |
| `zone` | the zone as `host:port`. The game connects only to this zone, and the gateway must forward to it |
| `gateway` | the gateway's WebTransport URL, e.g. `https://zone.example.org:4543/play/transport` |
| `certHash` | empty for a gateway with a CA-signed certificate. For a self-signed one: its SHA-256 in hex (the browser accepts these only for ECDSA P-256 certificates valid for under 14 days) |
| `security` | a `--security` word (`vie`, `opensec`, ...), or empty for the game's own order |
| `arena` | the arena to enter, or empty for the zone's default. `?arena=` in the page's URL overrides it |
| `links` | optional `register`, `forgot` and `website` links shown under the form |

## Host

- Serve the folder over HTTPS (browsers allow WebTransport only on a secure page) from an origin the
  gateway accepts: the gateway checks `Origin` exactly.
- Serve `.wasm` as `application/wasm`. Browsers refuse to stream-compile it otherwise.
- `config.json` should not be cached for long. The page asks for it with `no-cache`.

## Test locally

oss-server's test-zone kit runs a zone, a gateway (with a self-signed certificate) and a page on one
machine. It stays in the foreground, so in a second terminal build this page into the kit's page folder,
and the kit serves this build:

```bash
deploy/test-zone/local-test.sh --packs <oss-client>/examples <workdir>   # in oss-server
web/build.sh <workdir>/web/play                                           # in oss-client
```

Open the page the kit prints (`http://localhost:8000/play/` by default). `localhost` counts as a
secure page, so no certificate is needed for the page itself. Log in with any name and the zone password
the kit prints. Esc opens the menu, where 1–8 picks a ship. Arrow keys fly the ship and Ctrl fires.
Type and press Enter to chat.

The browser's console shows the game's log, including any panic. A tab the browser hides or throttles
stops drawing frames, and with them the game's network loop, so a zone may move a player in a background
tab to spectator for lag.
