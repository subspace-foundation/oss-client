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

## After the fixes

The full audit was run again on 2026-12-03, after the fixes merged. It used the same harness, the same 12 cells and the same settings (75 s per cell, a shot every 50 ticks). The code was this repository at 57ac63c, oss-core at 3c06b35 and oss-server at b993062. Fixes since the first run:

- oss-client#84: every update pushed
- oss-client#88: send on steering change
- oss-client#90: relayed uplink
- oss-client#93: late weapons fired
- oss-client#94: remote shots aged
- oss-client#95: jitter buffer by milliseconds
- oss-client#96: glide pin
- oss-core#34: 60 ms resend floor
- oss-core#35: shots from the report
- oss-core#39: glide over the report interval

The machine was otherwise idle apart from one unrelated program using one core.

Each "before" figure is from the first run's tables under Results; each "after" is from the re-run.
- Times are ms, p50/p95/p99, and aim error is pixels.
- *Aim error* is where the shooter's client drew a moving target when it fired.
- *Weapons lost* are weapons never fired on the other client.
- *Hit disagreement* is the share of shots where shooter and victim call the hit differently. Before, the victim's client is modelled as it was (the shot from the drawn ship, not advanced). After, it is modelled as it is now (from the reported position, advanced by its age).
- About 250 shots per cell, so hit differences of a few points are noise. The 150 s runs with pooled shots under oss-client#94 resolve them better.

### Headlines (100 ms ±20, 1% loss, `position_rate`)

- **A steering change reaches the wire at once:** steering change → packet sent is 0/28 ms, a stage first measured in this run.
  - Before #88, a steering change waited for the next scheduled send like any other tick. The `input → packet sent` row measures that wait: 24/45 ms.
  - That row counts every tick, so it is unchanged (27/49 ms): ticks with no steering change still wait for the schedule, as they should.
  - Estimated the same way as in the Top findings, a turn by one player is drawn on the other's screen about 0 + 117 ms p50 after it is made, against 24 + 130 = 155 ms before.
- **The age is nearly right:** the shortfall went from 40/56 to 3/15 ms.
  - Aim error at a moving target is 3/7/9 px instead of 7/17/22.
  - At 180 ms it is 6/10/16 instead of 12/27/32.
- **End to end:** sent → drawn is 13 ms sooner at p50 (117 against 130) and 12 ms at p95.
- **No weapons lost:** a weapon superseded in the same frame was lost before, up to 16 in 276 (5.8%) at 180 ms. Now none are lost in any cell, and late weapons are fired (3 at 180 ms).
- **Hit disagreement** (shooter and victim call a hit differently): with this run's about 250 shots per cell it is 6% → 1.6% of shots, and 14–17% → 3–8% at 180 ms. Those single-run figures are noisy.
  - The firmer measure is the paired one in oss-client#94: 1415 and 2098 shots, each scored both ways. It shows 4.5 percentage points less disagreement at 100 ms (9.0 → 4.5%) and 4.2 less at 180 ms (12.2 → 8.0%).
  - The first audit's model of this fix (its *fix* columns) predicted about 3% at 100 ms and 10% at 180 ms, with `position_rate`.

### Before and after, per profile

#### 0 ms

| measure | original 0x28: before → after | POS_EXT: before → after | POS_EXT + position_rate: before → after |
|---|---|---|---|
| input → packet sent | 86/187/197 → 82/182/192 | 85/185/195 → 81/181/191 | 23/43/44 → 24/45/46 |
| sent → drawn (end to end) | 8/24/25 → 15/24/25 | 25/28/28 → 18/26/26 | 16/29/32 → 18/25/29 |
| age short of real age | 1/13/14 → 7/15/16 | 3/12/13 → 9/17/18 | 11/15/17 → 9/15/19 |
| aim error at a moving target (px) | 3/6/20 → 3/5/9 | 4/7/10 → 3/6/8 | 2/5/7 → 2/7/9 |
| weapon fired → drawn, p99 | 23 → 17 | 23 → 27 | 33 → 31 |
| weapons lost (superseded) | 0/280 → 0/243 | 0/268 → 0/258 | 0/244 → 0/290 |
| hit disagreement | 4% (of 269) → 0.9% (of 233) | 4% (of 262) → 3.2% (of 245) | 2% (of 236) → 1.8% (of 277) |

#### 40 ms ±5

| measure | original 0x28: before → after | POS_EXT: before → after | POS_EXT + position_rate: before → after |
|---|---|---|---|
| input → packet sent | 82/183/199 → 85/186/198 | 82/182/192 → 81/187/198 | 23/43/44 → 24/45/51 |
| sent → drawn (end to end) | 67/78/86 → 53/69/70 | 73/88/90 → 64/80/82 | 71/87/90 → 62/71/77 |
| age short of real age | 19/33/36 → 3/13/19 | 16/29/30 → 12/25/27 | 16/28/32 → 1/16/21 |
| aim error at a moving target (px) | 5/12/15 → 5/7/9 | 5/10/15 → 5/9/11 | 4/9/11 → 2/5/7 |
| weapon fired → drawn, p99 | 93 → 68 | 90 → 82 | 92 → 72 |
| weapons lost (superseded) | 0/277 → 0/273 | 0/280 → 0/263 | 0/278 → 0/258 |
| hit disagreement | 4% (of 268) → 0.8% (of 259) | 3% (of 263) → 1.6% (of 254) | 3% (of 268) → 1.2% (of 244) |

#### 100 ms ±20, 1% loss

| measure | original 0x28: before → after | POS_EXT: before → after | POS_EXT + position_rate: before → after |
|---|---|---|---|
| input → packet sent | 88/189/199 → 82/183/198 | 83/185/196 → 81/185/195 | 24/45/51 → 27/49/50 |
| sent → drawn (end to end) | 130/141/149 → 120/137/141 | 133/151/155 → 122/139/149 | 130/147/152 → 117/135/141 |
| age short of real age | 45/53/60 → 3/14/21 | 46/58/63 → 8/21/25 | 40/56/58 → 3/15/20 |
| aim error at a moving target (px) | 9/20/24 → 7/10/11 | 9/22/25 → 8/11/14 | 7/17/22 → 3/7/9 |
| weapon fired → drawn, p99 | 148 → 238 | 156 → 151 | 155 → 221 |
| weapons lost (superseded) | 0/255 → 0/264 | 0/265 → 0/251 | 4/270 → 0/270 |
| hit disagreement | 8% (of 250) → 4.4% (of 253) | 14% (of 263) → 6.7% (of 240) | 6% (of 258) → 1.6% (of 260) |

#### 180 ms ±40, 3% loss

| measure | original 0x28: before → after | POS_EXT: before → after | POS_EXT + position_rate: before → after |
|---|---|---|---|
| input → packet sent | 89/189/199 → 82/185/196 | 81/186/196 → 82/183/193 | 24/45/51 → 22/49/50 |
| sent → drawn (end to end) | 218/238/255 → 199/229/394 | 220/243/254 → 203/235/246 | 217/241/252 → 202/226/237 |
| age short of real age | 78/97/105 → 6/19/26 | 87/108/117 → 2/19/25 | 65/85/91 → 6/16/22 |
| aim error at a moving target (px) | 14/35/55 → 11/19/30 | 14/33/52 → 11/19/27 | 12/27/32 → 6/10/16 |
| weapon fired → drawn, p99 | 467 → 446 | 475 → 461 | 467 → 483 |
| weapons lost (superseded) | 0/253 → 0/249 | 1/269 → 0/263 | 16/276 → 0/263 |
| hit disagreement | 14% (of 250) → 8.3% (of 240) | 17% (of 253) → 5.3% (of 247) | 14% (of 267) → 3.1% (of 259) |

### What got worse

- **0 ms profile, classic encoding:** sent → drawn p50 rose from 8 to 15 ms, and the age shortfall from 1 to 7 ms. p95 is unchanged, and POS_EXT improved (25 → 18). **Not a client regression; it was the replay's frame clock (oss-client#98).**
  - The replay's 60 Hz frames were locked to the trace's clock. A classic sender reports every 200 ms, which is exactly 12 frames, and at 0 ms nothing spreads the arrivals, so every report met the frame at the same point for the whole run. That point was set by when the run started. In one 30 s run, every report waited 16 ms for its frame (decoded → frame picks up 16/16/17).
  - Replaying that run's trace with the replay as it was at oss-client#83, #90 and #96 gives the same p50 (17 ms; p95 34), so no client change since the first audit moved it.
  - The replay's frames now drift 0.1% against the trace, as a display's do against the zone's. Same trace, before → after: sent → drawn 17/18/18 → 11/18/18, age short 7/8/8 → 5/11/12, and frame pick-up 16/16/17 → 10/16/17.
  - Every cell now picks up at 8/16/17, the even spread of a 16.7 ms frame. A run that drew a lucky phase now reads slightly higher instead: in the fresh run below, classic 0 ms went 11 → 13.
  - Fresh run on current main (75 s cells), the same traces replayed both ways. Sent → drawn and age short, p50/p95/p99, locked clock → drifting clock:

    | profile | measure | original 0x28 | POS_EXT | POS_EXT + position_rate |
    |---|---|---|---|---|
    | 0 ms | sent → drawn | 11/23/24 → 13/23/27 | 10/22/23 → 13/24/26 | 19/25/27 → 16/26/28 |
    | 0 ms | age short | 6/14/22 → 6/17/21 | 0/2/3 → 0/7/9 | 6/11/12 → 3/11/12 |
    | 40 ms ±5 | sent → drawn | 54/70/72 → 58/70/74 | 66/73/87 → 65/77/83 | 59/69/75 → 61/74/79 |
    | 40 ms ±5 | age short | 9/17/21 → 8/20/21 | 4/19/22 → 3/17/22 | −2/10/12 → −3/9/11 |
    | 100 ms ±20, 1% | sent → drawn | 119/133/139 → 118/134/140 | 125/139/149 → 123/141/146 | 115/133/142 → 116/136/143 |
    | 100 ms ±20, 1% | age short | 6/20/25 → 7/20/26 | 5/16/20 → 4/15/20 | −3/19/22 → −1/20/22 |

    Within a few ms either way, as a fair spread of frame phases should be. The client and its fixes are unchanged; only the measurement is. Figures above this note were taken with the locked clock, so a 0 ms cell in them may be off by up to half a frame (8 ms) by chance.
- **Small changes at 0 ms in the other encodings,** within a frame or a few pixels:
  - POS_EXT age shortfall rose from 3/12/13 to 9/17/18 ms (the same frame-phase chance, oss-client#98);
  - `position_rate` aim error p95/p99 went from 5/7 to 7/9 px.
- **Weapon fired → drawn p99 at 180 ms, `position_rate`:** 467 → 483 ms. One RTO per resend, as before (oss-core#40).
- **Weapon fired → drawn p99 at 100 ms**, 148 → 238 ms (classic) and 155 → 221 (`position_rate`): not a regression. About 255 weapons give a p99 that rests on two or three samples.
  - This run had 3–4 weapons resent after a loss (counted from the run's samples: weapons drawn more than 60 ms after the median), about the 1–2% that 1% loss each way gives.
  - Each now arrives about 115 ms after the median, instead of the 250 ms or more the old resend floor cost.
  - The first run happened to have no resent weapon in its top 1%. The same resends explain the classic sent → drawn p99 at 180 ms (255 → 394).
- **Kill seen p95 at 180 ms, classic,** 196 → 460 ms: three of 16 kills needed a resend (3% loss each way; from the run's samples), each about 250 ms late, which is one RTO at 180 ms RTT (oss-core#40).

### Delays left over 10 ms

| delay (100 ms profile, p50/p95) | what | issue |
|---|---|---|
| age short of real age 3–8/14–21 ms (12/25 at 40 ms, POS_EXT) | mostly the frame's time past its sim tick and the replay's clock (measurement); the rest is the clients' clock sync stepping by whole ticks (see below) | oss-core#42 (was oss-client#99) |
| steering change → packet sent 0/22–28 ms | rate limit of one such send per 3 ticks | oss-client#100 |
| a lost weapon or kill: +115 ms at 100 ms RTT, +250 ms at 180 ms | one RTO per loss | oss-core#40 |
| POS_EXT zone residence 5–6/11–13 ms | records wait for the zone's 10 ms tick | kept by design (oss-server#53) |
| decoded → frame picks up 8–9/16 ms | the client reads the network once a frame (60 Hz) | not ours to fix: the frame |
| frame → jitter buffer releases 0/17 ms (lossy profiles 0/17/33) | margin for measured jitter | the buffer's purpose |
| input → packet sent 82/183 ms on classic zones | ticks with no steering change wait for the send interval; nothing new is lost, as the receiver extrapolates the same path | none needed |

### Age short: where the rest comes from (oss-client#99)

"Age short of real age" was still 1–12 ms at p50 and 13–26 ms at p95 after
the fixes. Taken apart on the re-audit's traces:

- **Not the suspect named in #99.** POS_EXT records do carry the latency:
  an uplink of 0 is seen only at 0 ms, where it is right, and in about 1%
  of updates elsewhere.
- **About 5 ms of every p50 (0–10 ms) is the frame, not an error.** The row
  measures to the frame that draws the report. The client's simulation runs
  on the server's clock in whole ticks, and a report is carried forward to
  the current tick (`age` is the ticks since its stamp). The frame comes
  0–10 ms after that tick, and your own ship and every shot sit on the same
  tick grid, drawn interpolated. Rounding the age up would put remote ships
  a tick ahead of everything else half the time.
- **The replay's clock adds up to a tick each way.** It takes the receiver's
  first update as falling on a tick and never follows a resync. The bots'
  real tick phase is up to 10 ms from that.
- **What is left is the clients' clock sync,** in whole ticks.
  `oss-net` takes each client's server-clock offset from a single time sync
  every 5 s, in whole ticks, from `rtt*3/5`. With jitter, each resync moves
  the clock by a tick or more, and the rounding to whole ticks moves it
  even on a steady path. The re-audit's 75 s runs had 2–6 such steps per
  pair of clients at 0 ms, 3–10 at 40 ms, 7–13 at 100 ms and 18–20 at
  180 ms. While the sender's and
  the receiver's clocks differ, a remote ship is placed whole ticks early or
  late. At warbird speed that is 3–4 px a tick.

The new row "age short, on the clients' ticks" measures this alone. It runs
from the sender's tick the report was made at to the receiver's tick it is
placed at, against the ticks it is carried forward by, on each bot's own
clock as it ran. On the re-audit's traces (p50/p95/p99 ms):

| profile | measure | original 0x28 | POS_EXT | POS_EXT + position_rate |
|---|---|---|---|---|
| 0 ms | age short of real age | 8/18/20 | 11/16/18 | 11/16/17 |
| 0 ms | on the clients' ticks | 0/0/10 | 0/0/10 | 0/0/10 |
| 40 ms ±5 | age short of real age | 2/12/20 | 12/26/29 | 4/16/21 |
| 40 ms ±5 | on the clients' ticks | 0/10/10 | 0/10/10 | 0/10/10 |
| 100 ms ±20, 1% | age short of real age | 4/15/20 | 8/22/27 | 2/15/20 |
| 100 ms ±20, 1% | on the clients' ticks | 0/10/20 | 0/10/10 | 0/10/10 |
| 180 ms ±40, 3% | age short of real age | 6/18/26 | 3/19/25 | 6/16/21 |
| 180 ms ±40, 3% | on the clients' ticks | 0/20/40 | 0/20/40 | 0/20/20 |

A tick or more off, late or early (share of updates):

| profile | late | early |
|---|---|---|
| 0 ms | 2–3% | 17–44% |
| 40 ms | 12–28% | 10–27% |
| 100 ms | 17–25% | 15–36% |
| 180 ms | 30–37% | 33–43% |

The fix is in `oss-net`, not the client: keep the offset in milliseconds,
filter the samples, and do not step at each resync (oss-core#42).
Nothing in the client is changed for #99.

The harness runs every process on one machine, so the two bots' tick
phases happen to agree. Between machines, each client's clock would also
be 0–10 ms off the zone's (oss-core#42 covers that too). The `rtt*3/5`
rule puts every clock about RTT/10 ahead of the zone (+4, +9, +17 ms at 40,
100, 180 ms), which cancels between players of equal ping.

**After oss-core#43** (the offset kept in ms, estimated from the last 16
syncs and slewed at 2% instead of stepped; oss-client#112), same harness,
POS_EXT and POS_EXT + position_rate, before → after:

| profile | on the clients' ticks, p50/p95/p99 ms | clock steps per bot (a/b) |
|---|---|---|
| 0 ms | -0/0/10, -10/0/0 → -0/0/0, -1/1/11 | 2/0, 0/0 → 0/0, 0/0 |
| 40 ms ±5 | 0/10/20, 0/10/10 → 2/2/12, 1/3/11 | 8/6, 2/7 → 0/1, 0/0 |
| 100 ms ±20, 1% | 0/10/30, -0/10/20 → 2/2/12, -1/6/9 | 6/8, 9/11 → 0/0, 0/0 |
| 180 ms ±40, 3% | 0/10/20, -10/20/30 → 1/11/11, -1/8/12 | 8/7, 9/10 → 0/0, 0/1 |

The two bots' clocks, compared on the one machine's wall clock, went from
whole ticks apart (p95 10–31 ms) to within 1.5–4 ms (p95). Since the clock
now moves by fractions of a tick, `latency-report.py`'s `Clock` tracks each
bot's tick start over the run when one fixed phase does not fit its lines
(`--test-clock` covers both kinds of clock).

## Final re-run, all fixes in

The full audit was run once more on 2026-12-04, with the same harness, the same 12 cells and the same settings (75 s per cell, a shot every 50 ticks). The code was this repository at dfcfe27, oss-core at 3735682 and oss-server at 770281a. Fixes since the re-run above:

- oss-core#41, oss-server#57, oss-client#111: the death report and the kill message are urgent reliables, repeated once after 20 ms unless acked;
- oss-core#43, oss-client#112: the clock offset kept in ms and slewed, not stepped;
- oss-client#116: a steering change waits at most 2 ticks, not 3.

Each "before" is the re-run above (its kept traces, read with the current `latency-report.py`); each "after" is this run. Times are ms, p50/p95/p99, and aim error is pixels at a moving target.

**`latency-report.py` change.** The script now finds the packet that carries a steering change by trace order: the first packet the bot wrote after the input line. It used to accept a packet stamped up to 1 ms before the change. Since oss-core#43 the session clock that stamps the change is slewed and can sit several ms off the wall clock that stamps the packet. In this run the window then skipped the packet of the same step and counted the next one, about 46 ms later. That happened to 2–12% of the steering changes in the `position_rate` cells and one in the other cells, and gave a false p95 of 46 ms at 0 ms. On the kept traces of the re-run above, whose clock only stepped, the two ways agree except in one cell: 180 ms with `position_rate`, p95 21 → 29 ms. That cell is quoted as read now.

### Per profile, before → after

| profile | measure | original 0x28 | POS_EXT | POS_EXT + position_rate |
|---|---|---|---|---|
| 0 ms | steering change → packet sent | 0/22/23 → 0/11/18 | 0/21/22 → 0/18/20 | 0/25/26 → 0/17/18 |
| 0 ms | sent → drawn | 15/24/25 → 11/17/18 | 18/26/26 → 15/26/29 | 18/25/29 → 16/26/29 |
| 0 ms | age short of real age | 7/15/16 → 3/10/13 | 9/17/18 → 0/9/11 | 9/15/19 → 3/10/11 |
| 0 ms | aim error (px) | 3/5/9 → 3/5/7 | 3/6/8 → 3/5/7 | 2/7/9 → 1/3/6 |
| 0 ms | weapon fired → drawn | 15/16/17 → 11/18/18 | 24/26/27 → 16/26/28 | 14/30/31 → 18/25/28 |
| 40 ms ±5 | steering change → packet sent | 0/27/29 → 0/16/19 | 0/28/28 → 0/18/18 | 0/24/24 → 0/19/20 |
| 40 ms ±5 | sent → drawn | 53/69/70 → 59/69/73 | 64/80/82 → 63/77/84 | 62/71/77 → 61/72/78 |
| 40 ms ±5 | age short of real age | 3/13/19 → 1/12/16 | 12/25/27 → 4/9/14 | 1/16/21 → 7/12/18 |
| 40 ms ±5 | aim error (px) | 5/7/9 → 5/7/7 | 5/9/11 → 5/8/11 | 2/5/7 → 2/6/6 |
| 40 ms ±5 | weapon fired → drawn | 62/67/68 → 57/69/73 | 63/79/82 → 62/76/81 | 55/70/72 → 61/73/77 |
| 40 ms ±5 | death reported → others see kill | 48/60/60 → 46/50/50 | 48/59/59 → 44/50/50 | 46/51/51 → 47/51/51 |
| 100 ms ±20, 1% | steering change → packet sent | 0/23/28 → 0/13/16 | 0/22/26 → 0/12/15 | 0/28/29 → 0/15/19 |
| 100 ms ±20, 1% | sent → drawn | 120/137/141 → 118/133/139 | 122/139/149 → 122/140/147 | 117/135/141 → 117/136/145 |
| 100 ms ±20, 1% | age short of real age | 3/14/21 → 6/14/15 | 8/21/25 → 9/15/17 | 3/15/20 → 5/17/20 |
| 100 ms ±20, 1% | aim error (px) | 7/10/11 → 8/11/19 | 8/11/14 → 8/10/14 | 3/7/9 → 3/7/10 |
| 100 ms ±20, 1% | weapon fired → drawn | 121/138/238 → 118/136/143 | 123/140/151 → 125/142/242 | 122/138/221 → 119/139/152 |
| 100 ms ±20, 1% | death reported → others see kill | 107/125/125 → 114/126/126 | 111/121/121 → 111/122/122 | 107/119/119 → 110/139/139 |
| 180 ms ±40, 3% | steering change → packet sent | 0/26/26 → 0/11/16 | 0/23/23 → 0/16/19 | 0/29/29 → 0/19/20 |
| 180 ms ±40, 3% | sent → drawn | 199/229/394 → 201/229/412 | 203/235/246 → 205/233/245 | 202/226/237 → 202/228/239 |
| 180 ms ±40, 3% | age short of real age | 6/19/26 → 5/17/20 | 2/19/25 → 1/9/11 | 6/16/22 → 4/25/29 |
| 180 ms ±40, 3% | aim error (px) | 11/19/30 → 11/20/23 | 11/19/27 → 11/20/59 | 6/10/16 → 6/11/18 |
| 180 ms ±40, 3% | weapon fired → drawn | 196/229/446 → 202/234/442 | 203/235/461 → 206/241/452 | 206/233/483 → 207/232/455 |
| 180 ms ±40, 3% | death reported → others see kill | 194/460/460 → 190/223/223 | 187/221/221 → 190/219/219 | 192/218/218 → 189/218/218 |

The kill row at 0 ms is 3/3/3 → 3–4 ms in every cell, and is left out above. Each cell has 16 kills, so a kill's p95 is its slowest sample or close to it.

Other measures, after:
- **Clock steps** (whole-tick moves of a bot's clock, per bot): 0–2 per 75 s run in every cell (none in either bot in 6 of the 12). Before oss-core#43 the POS_EXT cells measured 0–11.
- **Weapons lost** (superseded in a frame): 0 in every cell. 5 late weapons were fired at 180 ms with `position_rate`.
- **Bytes/s per bot, up / down:** classic 313–321 / 372–392, POS_EXT 301–331 / 455–481, `position_rate` 939–955 / 1204–1259. Before: 304–314 / 358–385, 300–323 / 446–465, 920–980 / 1190–1293. The difference is within a few percent, and both directions move together, which looks like run-to-run variation rather than any one fix.

### What changed

- **A steering change waits at most 2 ticks:** steering change → packet sent p95 went from 21–29 to 11–19 ms (read the same way on both runs), and p99 from 22–29 to 15–20 ms (oss-client#116).
- **A lost kill no longer costs a timeout:** at 180 ms with classic packets, the slowest kills went from 460 to 223 ms (oss-core#41). The other kill rows are unchanged within their 16 samples.
- **The clocks hold still:** 0–2 tick steps per run instead of up to 11 (oss-core#43). The two bots' clocks agree within a few ms, as measured under oss-core#43 above.
- **Age short and aim error:** mostly unchanged, within noise. POS_EXT age short improved the most (p95 17–25 → 9–15 ms). `position_rate` at 180 ms is worse at p95 (16 → 25 ms), but its aim error stayed at 6/11/18 px. That cell also had 55 of 2701 updates superseded in one frame, against 3–5 in the classic and POS_EXT cells at 180 ms.
- **Weapon fired → drawn:** the same as before. The tails at the lossy profiles (p99 143–242 ms at 100 ms, 442–455 at 180 ms) are weapons lost on the way to the zone and resent after a timeout. See oss-client#119.

### What is left, ranked by how much it delays reading another player (100 ms profile)

| # | delay | size | status |
|---|---|---|---|
| 1 | a weapon lost on the uplink waits one timeout: the client sends weapon positions reliably | +100 ms on 1% of weapons at 100 ms, +250 ms on 3% at 180 ms | **oss-client#119** (send them urgent, as the death report) |
| 2 | the network path itself, sent → zone → receiver | 51–54 + 51–54 ms each way at 100 ms | not ours |
| 3 | the receiver reads the network once a frame | decoded → frame picks up 8/16 ms | the 60 Hz frame |
| 4 | jitter buffer margin on lossy, jittery paths | 0/17/33 ms at 100 and 180 ms | the buffer's purpose |
| 5 | POS_EXT records wait for the zone's tick | zone receives → sends 3–6/12–14 ms | kept by design (oss-server#53) |
| 6 | steering-change rate cap | 0/11–19 ms | kept by design (oss-client#116: two ticks, the rate offered to the zone) |
| 7 | age short | 1–9/9–17 ms (p95 25 ms at 180 ms with `position_rate`) | mostly the frame's time past its tick; nothing over a frame left |
| 8 | input → packet sent on classic zones | 82/185 ms | none needed: ticks with no steering change wait for the schedule, and the receiver extrapolates the same path |

Apart from oss-client#119, everything left is the network, the display frame or a deliberate rate limit. The movement and combat latency audit is done once #119 is fixed.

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
  release frame is the frame that draws the report. Since oss-client#98 the
  frame clock runs 0.1% slow (59.94 Hz), as a display's is not locked to
  the zone's clock. Before, it was locked to the trace's, and the 200 ms
  classic send interval is exactly 12 frames, so every classic report
  landed at the same point in a frame for a whole run, set by when the run
  started: a 0 ms classic cell waited 0–16 ms a frame by chance of the run
  (see "What got worse"). Frames per second,
  render time and display lag are not measured.
- **Input → packet sent.** Every simulation tick counts as a possible
  moment of input (a player's input is not tied to the send schedule): the
  wait from the tick until the next packet carrying it.
- **Steering change → packet sent** (since oss-client#88): the same, only for
  the ticks where the thrust or turn controls changed. Before #88 such a tick
  waited like any other, so the row above stood for it.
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
client extrapolates a report by than its real age when released, at the
frame that draws it (so it includes the frame's 0–10 ms past its sim tick).
Since oss-client#99 the report also gives "age short, on the clients'
ticks": the same on each bot's own tick grid, which leaves the frame out
(see "Age short: where the rest comes from").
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
