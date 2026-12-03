# Movement and combat latency audit

How late players see each other's movement, shots and kills, stage by stage,
measured with the real client code and the real zone over simulated network
paths. Measured on 2026-12-03 against oss-server main and this repository's
main (oss-core pinned as in `oss-core.rev`). This is the measurement; each
fix it proposes is its own issue (tracking: oss-server#47).

## Top findings

Ranked by the delay or error they add, at the 100 ms ±20 / 1% profile unless
said otherwise (p50/p95):

| # | finding | cost | fix (issue) | expected gain |
|---|---|---|---|---|
| 1 | Positions are sent only every send interval. With the default zone's `SendPositionDelay` (20 ticks) a control change waits for the next packet. | input → packet sent 88/189 ms (classic), 24/45 ms with `position_rate` | send at once when the steering controls change (oss-client#78) | about 15–20 ms p50 with `position_rate`, 70+ ms against classic zones |
| 2 | The client ages a report from the server's receive stamp and ignores the uplink latency the server relays, so a moving ship is extrapolated short by the sender's one-way delay. **Fixed since, by oss-client#90** (age short 5/21 ms and target error p95 14 px at 100 ms; −3/17 ms and 16 px at 180 ms). | age short by 45/53 ms (19 ms at 40 ms, 78 ms at 180 ms); target error at firing 7/17 px (`position_rate`) | use the relayed latency (oss-client#79) | target error p95 17 → 9 px (100 ms), 27 → 15 px (180 ms) |
| 3 | Reliable weapon packets and kill messages wait at least 250 ms before a resend. | weapon fired → drawn p99 467 ms vs 255 ms for positions (3% loss); kill seen p95 368 ms vs 112 ms median (1% loss) | resend sooner (oss-core#32) | about 150–200 ms off the lossy-path tail |
| 4 | Remote ship corrections glide in over 200 ms, so a ship is drawn partly where it was. | with the right age, removing the glide takes target error p95 9 → 5 px (100 ms) and 15 → 8 px (180 ms) | shorter glide (oss-client#80) | up to half the remaining error at firing. **Fixed since: the glide follows the report interval, 60–200 ms (oss-core#36, #38),** p95 10 → 6 px (100 ms), 18 → 13 px (180 ms) with `position_rate`, from the glide-length table of a later 150 s run |
| 5 | Two updates from one player in one frame: only the newer is drawn, so a weapon in the older one never appears. **Fixed since, by oss-client#84.** | 1.5% of weapons lost (100 ms), 5.8% (180 ms), with `position_rate` | push every update (oss-client#81) | no shots lost this way |
| 6 | Remote shots start at the shooter's drawn position with no age, so they are late on the victim's screen by the whole path. | shooter-hit / victim-miss in 8–11% of shots at 180 ms | advance by age (oss-core#33) | 11 → 6% with POS_EXT at 180 ms; elsewhere within the noise |
| 7 | POS_EXT records wait for the zone's 10 ms tick; 0x28 goes out at once. | zone residence 6/14 ms vs 0/1 ms | flush per inbound batch (oss-server#48) | about 5 ms p50, 10 ms p95 |
| 8 | The jitter buffer releases on whole ticks, so it holds a frame even on a steady path. | frame → release 17 ms even at 0 ms jitter (POS_EXT) | release by ms (oss-client#82) | about 5–8 ms p50 on steady paths. **Fixed since, by oss-client#95**: the hold came from the client reading the network once a frame, which the margin took for jitter; frame → release p50 is now 0 at 0 and 100 ms, sent → drawn p50 1–16 ms less |

Not ours to fix, for scale: the network itself (one way each leg, about half
the profile's round trip) and waiting for the next frame (60 Hz: 8/16 ms).

Taken together, a turn by player A reaches player B's screen (input → drawn)
at about 24 + 130 = 155 ms p50 with `position_rate` at the 100 ms profile, of
which about 100 ms is the network. Fixes 1, 7 and 8 take about 25–30 ms off
that; fixes 2 and 4 make what is drawn closer to the truth rather than
earlier.

## Method

`scripts/latency-audit.sh` runs everything; it takes about 16 minutes:

```bash
OSS_SERVER_DIR=../oss-server scripts/latency-audit.sh /tmp/latency-work
```

- **Zone.** The default zone from oss-server, as shipped, on localhost. Three
  encodings: *original 0x28* (POS_EXT off, position_rate off, bots
  advertise no client features so nothing is batched), *POS_EXT*, and
  *POS_EXT + position_rate* (5 ticks).
- **Network.** Each bot reaches the zone through its own
  `scripts/latency-proxy.py`, which delays each datagram, each way, by half
  the profile's round trip plus a uniform jitter of up to half its spread,
  and drops the profile's loss percentage each way. Profiles, as round
  trips to the zone (half each way): 0 ms; 40 ms ±5; 100 ms ±20 with 1%
  loss; 180 ms ±40 with 3% loss. A path from A to B
  crosses two such legs. Datagrams may be reordered by the jitter, as with
  Linux netem. The proxy logs when every datagram came in and went out.
- **Ships.** Two `oss-bot`s in warbirds, 250 px apart in open space, fly the
  same 15 s cycle: held still, coasting straight, thrusting while turning (a
  circle), thrusting forward and back, and weaving (thrust with left and
  right turns in turn; SubSpace ships cannot strafe, and this is what players
  do instead). Each fires its gun twice a second and reports its own death
  every 7 or 11 s. 75 s per run; both directions pooled.
- **Timestamps.** Each bot (`--trace`) logs its ship every tick, every
  position packet it sends and every update it decodes (all of them: the
  session's `trace_positions`), on the wall clock. A received update is paired
  with the packet it came from by content; the proxy logs then split the
  path: sent → zone receives (uplink), zone receives → zone sends (time in
  the zone), zone sends → receiver gets (downlink), receiver gets → decoded
  (the bot polls every 1 ms).
- **Frame and jitter buffer.** `examples/playout_replay.rs` replays each
  bot's received stream through the client's own jitter buffer
  (`game::playout`, automatic margin, the default) against a 60 Hz frame
  clock, exactly as the client fed it when measured: everything that
  arrived since the last frame is decoded, then for each `PlayerMoved` event
  the player's current position is pushed, then due reports are released
  and drawn. (oss-client#84 has since made the client push each update
  itself; the replay does that now, and `--coalesce` gives the old way.
  Since oss-client#90 the client carries a report forward by its age plus
  the sender's relayed uplink; the trace records that uplink and the replay
  adds it the same way, and a trace without it counts as 0.) The
  release frame is the frame that draws the report. Frames per second,
  render time and display lag are not measured.
- **Input → packet sent.** Every simulation tick counts as a possible
  moment of input (a player's input is not tied to the send schedule): the
  wait from the tick until the next packet carrying it.
- **Shots.** For each shot, the shooter's view of the target is rebuilt from
  the shooter's released reports the way oss-sim draws a remote ship (each
  report carried forward by its age, corrections under 64 px glided in over
  the ticks since the previous report, 60–200 ms, since oss-core#38; 200 ms
  before; walls ignored) and compared with where
  the target really was. The glide-length table replays the same reports,
  at the true age, with other glide lengths: the aim error at a moving
  target, and how often the drawn ship steps 2 px or more in one 60 Hz
  frame beyond its own velocity.
  For who-calls-the-hit, the shooter aims at its view of the target with
  lead, plus a random sideways offset of up to three ship radii, and a
  warbird bullet (2 px a tick plus the ship's velocity, radius 14 px) is
  followed: *shooter hit* in the shooter's view; *victim hit* on the victim's
  client, where the shot appears when its report is released, at the
  shooter's drawn position, without being advanced (what oss-sim
  `fire_remote` does); *truth hit* against where both ships really were.
  *Fix* advances the shot by its real age from where it was really fired
  (what `fire_remote` does since oss-core#33, given the full age).
  Each cell shows a 95% interval. About 250 shots per cell at the default
  rate, so differences of a few points are noise; a second table compares
  disagreement now and with the fix shot by shot (paired), which resolves
  a smaller change from the same shots.
- **Kills.** Death reported (the victim's death packet leaves it) → the other
  player decodes the kill.

## Built-in delays found in the code

- **Client send interval** (`Session::position_interval`): every
  `Misc:SendPositionDelay` ticks (20 in the default zone), or the
  `position_rate` grant (5); weapons go at once. No packet on a change of
  controls (finding 1).
- **Weapons sent reliably** by the client (`Session::send_position`), so a
  lost one waits for oss-net's resend, floor 250 ms (finding 3). The zone
  relays them unreliably and urgently.
- **Zone flush:** the original relay sends when each inbound batch has been
  handled (0–1 ms); POS_EXT and batched 0x39/0x3A entries go on the 10 ms
  tick timer (finding 7).
- **Stamps:** the zone stamps relayed updates with its own time and sends
  the sender's uplink separately; the client ignored the latter (finding 2;
  fixed since by oss-client#90).
- **Jitter buffer** (`game::playout`): margin follows the jitter, whole
  ticks (finding 8); typically one or two frames (17–33 ms).
- **Extrapolation and glide** (oss-sim `set_remote_state`): carried forward
  by age, corrections glide over 200 ms (finding 4; since oss-core#38, over
  the report interval within 60–200 ms).
- **Coalescing** in the client's event handling (finding 5; fixed since by oss-client#84).
- **Remote shots** not advanced by age (finding 6; fixed since by
  oss-core#33 and oss-client#92).
- Positions queued behind reliable traffic: not seen. Positions are
  unreliable and sent at once; only the reliable weapons and kill messages
  pay for a lost reliable.

## Results

Milliseconds, p50/p95/p99. "age short of real age" is how much less the
client extrapolates a report by than its real age when released.
"superseded" counts updates (and weapons) replaced by a newer one from the
same player in one frame, so never drawn.



#### 0 ms

| stage | original 0x28 | POS_EXT | POS_EXT + position_rate |
|---|---|---|---|
| input → packet sent | 86/187/197 | 85/185/195 | 23/43/44 |
| sent → zone receives | 0/0/0 | 0/0/0 | 0/0/0 |
| zone receives → zone sends | 0/0/0 | 3/9/10 | 5/8/10 |
| zone sends → receiver gets | 0/0/0 | 0/0/0 | 0/0/0 |
| receiver gets → decoded | 1/1/2 | 1/1/2 | 1/1/2 |
| decoded → frame picks up | 5/8/8 | 7/13/14 | 6/16/17 |
| frame → jitter buffer releases | 0/17/17 | 17/17/17 | 0/17/17 |
| sent → drawn (end to end) | 8/24/25 | 25/28/28 | 16/29/32 |
| age short of real age | 1/13/14 | 3/12/13 | 11/15/17 |
| weapon: fired → drawn | 20/22/23 | 21/23/23 | 17/33/33 |
| death reported → others see kill | 2/3/3 | 3/3/3 | 3/3/3 |
| superseded in one frame (never drawn) | 0/840 updates, 0/280 weapons | 0/849 updates, 0/268 weapons | 26/3072 updates, 0/244 weapons |

#### 40 ms ±5

| stage | original 0x28 | POS_EXT | POS_EXT + position_rate |
|---|---|---|---|
| input → packet sent | 82/183/199 | 82/182/192 | 23/43/44 |
| sent → zone receives | 23/30/32 | 25/30/32 | 23/27/30 |
| zone receives → zone sends | 0/0/5 | 6/13/14 | 5/12/14 |
| zone sends → receiver gets | 24/30/32 | 24/31/32 | 23/27/30 |
| receiver gets → decoded | 1/1/2 | 1/1/2 | 1/1/2 |
| decoded → frame picks up | 9/16/16 | 8/16/16 | 7/16/16 |
| frame → jitter buffer releases | 0/17/33 | 17/17/17 | 17/17/33 |
| sent → drawn (end to end) | 67/78/86 | 73/88/90 | 71/87/90 |
| age short of real age | 19/33/36 | 16/29/30 | 16/28/32 |
| weapon: fired → drawn | 61/78/93 | 72/89/90 | 74/90/92 |
| death reported → others see kill | 48/59/59 | 49/60/60 | 46/51/51 |
| superseded in one frame (never drawn) | 0/836 updates, 0/277 weapons | 1/839 updates, 0/280 weapons | 100/2928 updates, 0/278 weapons |

#### 100 ms ±20, 1% loss

| stage | original 0x28 | POS_EXT | POS_EXT + position_rate |
|---|---|---|---|
| input → packet sent | 88/189/199 | 83/185/196 | 24/45/51 |
| sent → zone receives | 54/62/65 | 54/63/65 | 51/61/63 |
| zone receives → zone sends | 0/1/9 | 6/14/19 | 5/11/14 |
| zone sends → receiver gets | 54/62/66 | 53/62/66 | 52/62/65 |
| receiver gets → decoded | 1/1/2 | 1/1/2 | 1/2/2 |
| decoded → frame picks up | 8/16/16 | 9/16/16 | 9/16/17 |
| frame → jitter buffer releases | 17/33/33 | 17/33/33 | 17/33/33 |
| sent → drawn (end to end) | 130/141/149 | 133/151/155 | 130/147/152 |
| age short of real age | 45/53/60 | 46/58/63 | 40/56/58 |
| weapon: fired → drawn | 124/141/148 | 135/154/156 | 131/146/155 |
| death reported → others see kill | 112/368/368 | 108/362/362 | 106/122/122 |
| superseded in one frame (never drawn) | 2/850 updates, 0/255 weapons | 2/812 updates, 0/265 weapons | 43/2888 updates, 4/270 weapons |

#### 180 ms ±40, 3% loss

| stage | original 0x28 | POS_EXT | POS_EXT + position_rate |
|---|---|---|---|
| input → packet sent | 89/189/199 | 81/186/196 | 24/45/51 |
| sent → zone receives | 94/112/116 | 94/111/116 | 93/110/113 |
| zone receives → zone sends | 0/0/20 | 5/13/16 | 4/12/29 |
| zone sends → receiver gets | 93/112/117 | 92/111/116 | 92/111/115 |
| receiver gets → decoded | 1/1/2 | 1/1/2 | 1/1/2 |
| decoded → frame picks up | 8/16/17 | 9/16/17 | 9/16/17 |
| frame → jitter buffer releases | 17/33/50 | 17/33/50 | 17/50/50 |
| sent → drawn (end to end) | 218/238/255 | 220/243/254 | 217/241/252 |
| age short of real age | 78/97/105 | 87/108/117 | 65/85/91 |
| weapon: fired → drawn | 218/239/467 | 221/242/475 | 219/249/467 |
| death reported → others see kill | 181/196/196 | 185/218/218 | 196/220/220 |
| superseded in one frame (never drawn) | 1/759 updates, 0/253 weapons | 2/794 updates, 1/269 weapons | 125/2701 updates, 16/276 weapons |

#### Shots: where the shooter saw the target (pixels, p50/p95/p99)

| profile | encoding | stationary | straight | turning | thrusting | weave | all |
|---|---|---|---|---|---|---|---|
| 0 ms | original 0x28 | 0/0/4 | 1/3/27 | 3/4/5 | 3/5/5 | 4/8/42 | 3/6/20 |
| 40 ms ±5 | original 0x28 | 0/0/0 | 4/5/6 | 6/7/8 | 5/8/8 | 9/15/15 | 5/12/15 |
| 100 ms ±20, 1% loss | original 0x28 | 0/7/15 | 7/9/29 | 9/11/11 | 7/13/21 | 16/23/24 | 7/20/24 |
| 180 ms ±40, 3% loss | original 0x28 | 0/15/20 | 12/16/16 | 14/18/32 | 12/17/17 | 26/40/104 | 12/33/40 |
| 0 ms | POS_EXT | 0/2/4 | 2/4/4 | 4/5/14 | 4/5/6 | 5/8/10 | 3/7/10 |
| 40 ms ±5 | POS_EXT | 0/0/4 | 3/5/6 | 6/8/9 | 5/8/9 | 8/15/47 | 5/10/15 |
| 100 ms ±20, 1% loss | POS_EXT | 0/11/14 | 7/12/41 | 10/12/15 | 7/13/16 | 17/24/25 | 8/20/25 |
| 180 ms ±40, 3% loss | POS_EXT | 0/0/25 | 13/17/75 | 14/21/55 | 13/17/37 | 23/39/52 | 13/32/52 |
| 0 ms | POS_EXT + position_rate | 0/0/3 | 2/4/4 | 2/3/4 | 1/3/4 | 4/7/10 | 2/4/7 |
| 40 ms ±5 | POS_EXT + position_rate | 0/0/0 | 3/5/6 | 4/5/6 | 3/6/7 | 7/11/12 | 3/9/11 |
| 100 ms ±20, 1% loss | POS_EXT + position_rate | 0/5/13 | 7/10/10 | 6/9/10 | 5/10/10 | 12/22/22 | 7/17/22 |
| 180 ms ±40, 3% loss | POS_EXT + position_rate | 0/16/43 | 11/19/30 | 11/15/16 | 9/16/18 | 20/32/35 | 11/26/33 |

#### What if: where the shooter saw a moving target (pixels, p50/p95/p99)

Measured with the glide of the time, a fixed 200 ms ("no glide" is 0). Since oss-core#38 the glide follows the report interval; a fresh run's glide-length table shows that and other lengths.

| profile | encoding | now | true age | no glide | true age, no glide |
|---|---|---|---|---|---|
| 0 ms | original 0x28 | 3/6/20 | 3/5/20 | 1/4/9 | 1/4/6 |
| 40 ms ±5 | original 0x28 | 5/12/15 | 5/7/9 | 3/8/11 | 1/3/5 |
| 100 ms ±20, 1% loss | original 0x28 | 9/20/24 | 8/11/12 | 8/19/23 | 7/9/11 |
| 180 ms ±40, 3% loss | original 0x28 | 14/35/55 | 13/18/26 | 11/33/52 | 7/17/26 |
| 0 ms | POS_EXT | 4/7/10 | 4/6/8 | 2/4/7 | 1/4/4 |
| 40 ms ±5 | POS_EXT | 5/10/15 | 6/8/11 | 2/7/10 | 1/3/4 |
| 100 ms ±20, 1% loss | POS_EXT | 9/22/25 | 8/12/14 | 9/21/24 | 7/11/13 |
| 180 ms ±40, 3% loss | POS_EXT | 14/33/52 | 13/19/41 | 11/32/51 | 7/19/27 |
| 0 ms | POS_EXT + position_rate | 2/5/7 | 2/4/5 | 2/4/7 | 1/3/4 |
| 40 ms ±5 | POS_EXT + position_rate | 4/9/11 | 3/6/6 | 2/7/10 | 1/3/4 |
| 100 ms ±20, 1% loss | POS_EXT + position_rate | 7/17/22 | 6/9/10 | 5/16/20 | 2/5/7 |
| 180 ms ±40, 3% loss | POS_EXT + position_rate | 12/27/32 | 11/15/18 | 8/23/31 | 5/8/10 |

#### Shots: who calls the hit (percent of shots)

| profile | encoding | target | shots | shooter hit | victim hit | truth hit | shooter hit, victim miss | shooter miss, victim hit | fix: shooter hit, victim miss | fix: shooter miss, victim hit |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 ms | original 0x28 | all | 269 | 26 | 24 | 25 | 3 | 1 | 1 | 1 |
| 40 ms ±5 | original 0x28 | all | 268 | 19 | 18 | 17 | 3 | 1 | 3 | 1 |
| 100 ms ±20, 1% loss | original 0x28 | all | 250 | 14 | 14 | 15 | 4 | 4 | 2 | 2 |
| 180 ms ±40, 3% loss | original 0x28 | all | 250 | 22 | 20 | 22 | 8 | 6 | 9 | 2 |
| 0 ms | POS_EXT | all | 262 | 25 | 24 | 24 | 2 | 2 | 3 | 2 |
| 40 ms ±5 | POS_EXT | all | 263 | 13 | 10 | 11 | 3 | 0 | 1 | 0 |
| 100 ms ±20, 1% loss | POS_EXT | all | 263 | 30 | 22 | 25 | 11 | 3 | 11 | 2 |
| 180 ms ±40, 3% loss | POS_EXT | all | 253 | 23 | 17 | 19 | 11 | 6 | 6 | 2 |
| 0 ms | POS_EXT + position_rate | all | 236 | 18 | 18 | 19 | 1 | 1 | 0 | 0 |
| 40 ms ±5 | POS_EXT + position_rate | all | 268 | 18 | 16 | 17 | 2 | 1 | 0 | 0 |
| 100 ms ±20, 1% loss | POS_EXT + position_rate | all | 258 | 10 | 10 | 12 | 3 | 3 | 1 | 2 |
| 180 ms ±40, 3% loss | POS_EXT + position_rate | all | 267 | 26 | 20 | 22 | 10 | 4 | 9 | 1 |

## Limits

- Simulated networking on one machine, not real ISPs: delay, jitter and loss
  are drawn independently per datagram, with no bursts, queues that build
  under load, or route changes. Real paths are burstier.
- Continuum's internals are not measured, nor are rendering time, display
  lag (monitor) or input-device lag: "drawn" means released in the frame
  that draws it.
- Two ships in one arena; the zone was idle otherwise, so zone residence
  does not include load.
- The hit model is a model: aim is free (not 40 directions), walls are
  ignored, and the bullet is one radius-14 ship against one bullet path.
  It is meant for comparing views and fixes, not for absolute hit rates.
- Bots poll every 1 ms; the graphical client handles the network once a
  frame, which the replay accounts for.

## Re-running and extending

`scripts/latency-report.py WORKDIR` rebuilds the tables from a work folder.
`LATENCY_ENCODINGS`, `LATENCY_PROFILES` and `LATENCY_SECONDS` choose a
subset, `LATENCY_FIRE_EVERY` the ticks between shots (more shots for the
hit model), and `LATENCY_PORT` a port (by default a free one is found, so runs
can go side by side; see the script's header); a fix's PR can quote the before and after
from the same harness.
