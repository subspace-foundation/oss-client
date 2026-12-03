# Replay regression cases and the render smoke

Two gates guard what the client does with a game it is shown: one for what a recording
*means*, one for whether the client can *draw* it.

## The replay gate

`crates/oss-session/tests/replay_regression.rs` plays every recording in
`crates/oss-session/tests/replays/` back through the session layer, headless, and writes
down what happened: each event, with its time and how the player it concerns stood at
that moment (ship, team, score, position), then the roster at the end. That transcript
must equal the case's `.expected` file line for line. It runs in plain `cargo test`, so
CI checks it on Linux, Windows and macOS on every push.

```sh
cargo test -p oss-session --test replay_regression
```

**Tolerance: none.** Playback has no clock, network or randomness of its own, so the same
recording always produces the same transcript, on every platform. A difference is a
change in behaviour, and the failure names the first line that differs.

### When a change is meant to alter a transcript

Rewrite the expected files, then read the difference as part of the change:

```sh
OSS_BLESS_REPLAYS=1 cargo test -p oss-session --test replay_regression
git diff crates/oss-session/tests/replays/
```

Say in the pull request why each changed line changed. A bless that nobody can explain
is a regression with its test switched off.

## Adding a case

A case is two files with the same name: `<case>.ossr`, the recording, and
`<case>.expected`, its transcript. Record a new one for behaviour the existing case does
not reach: a kill, a flag game, a team change, a file download, a long session.

**Record against a zone you run on your own machine, with invented names.** A recording
holds everything the zone sent, so one made in a real zone carries other people's names
and that zone's settings into the repository. Recordings made with `--record` in a real
zone are fine for a bug report; they are not test cases.

The ignored `record_case` test does this for you. It starts a local `oss-server` with a
fresh zone, two `oss-bot`s that log in, take ships, fly and speak, and a spectator that
records what it is sent while its camera follows a ship:

```sh
cargo build -p oss-bot
OSS_SERVER_BIN=<path to an oss-server build> \
  cargo test -p oss-session --test replay_regression record_case -- --ignored --nocapture
OSS_BLESS_REPLAYS=1 cargo test -p oss-session --test replay_regression
```

| Variable | Default | Meaning |
|---|---|---|
| `OSS_SERVER_BIN` | (required) | The `oss-server` program to run. |
| `OSS_BOT_BIN` | `target/debug/oss-bot` | The `oss-bot` program to run. |
| `OSS_REPLAY_SECS` | `8` | How long to record. |
| `OSS_REPLAY_CASE` | `two-bots` | The case's file name, without extension. |

For behaviour the bots cannot produce, change what `record_case` starts (the bots'
options are in it), or record with the client's own `--record <file.ossr>` while playing
in a local zone (see [testing.md](testing.md#a-minimal-relay-zone)), and copy the file in.

Keep cases small: a few seconds and a few kilobytes is enough to pin a behaviour, and
every case is read on every test run. Then check the transcript says what you meant to
pin — that the bots' positions appear, that the event you were after is there — before
committing it. A case that records nothing interesting passes forever and guards nothing.

`a_changed_recording_is_caught` alters one byte of the `two-bots` case and expects a
different transcript, which is what proves the gate can fail. If you replace that case,
keep a chat line it can find, or move the check to the new one.

## The render smoke

`crates/oss-client/tests/render_smoke.rs` runs the client as a program, in a window, with
`--screenshot`: once on the built-in sandbox map and once with `--replay` of the
`two-bots` case. Each run must leave by itself, successfully, within two minutes, and the
saved frame must decode, be window-sized and hold at least 16 colours.

The tests are `#[ignore]`d because they need a display and something to draw with. CI's
`render-smoke` job runs them on Linux under a virtual X server with Mesa's software Vulkan
and GL drivers:

```sh
xvfb-run -a cargo test -p oss-client --test render_smoke -- --ignored --nocapture
```

Linux only: the hosted Windows and macOS runners have no GPU path a window can draw with.
On a desktop the tests run as they are. A process with no access to the screen (a
background job on macOS, for example) gets a window that is never asked to redraw, so the
screenshot is never taken and the run times out.

**The check is structural, not a comparison with a stored image.** The screenshot is
taken after a wall-clock delay, so which simulation tick it shows depends on the machine's
speed. A software rasteriser is also not promised to produce identical bytes from one
Mesa release to the next. A stored image would fail for those reasons rather than for a
fault in the client. So the smoke checks what a broken frame gets wrong: a crash, a hang,
a missing file, or a frame of one colour. What the replay contains is checked exactly by
the replay gate above, without drawing.
