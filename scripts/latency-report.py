#!/usr/bin/env python3
"""Turns a latency-audit.sh work folder into the report (docs/latency-audit.md).

Usage: latency-report.py WORKDIR
       latency-report.py --test-clock   (checks Clock on synthetic clocks)

WORKDIR holds <encoding>/<profile>/ runs, each with the two bots' traces
(a.csv, b.csv), their jitter-buffer replays (a.replay.csv, b.replay.csv) and
the two proxies' logs (proxy-a.csv, proxy-b.csv). Both directions (a to b
and b to a) count. Prints Markdown.

Ship and weapon numbers used by the hit model are the default zone's warbird:
radius 14 px, bullets 2000 px/10 s (2 px a tick) added to the ship's own
velocity, alive 550 ticks.
"""

import bisect
import math
import os
import random
import sys
from collections import defaultdict

RADIUS = 14.0  # px
BULLET = 2.0  # px per tick
ALIVE = 550  # ticks
# oss-sim remote.rs: the ticks since the previous report, within 6..=20
# (oss-core#38); a fixed 20 before oss-core#36. A pair is (shortest, longest).
LERP_TICKS = (6, 20)
GLIDES = [0, 2, 4, 6, 10, 20, (6, 20)]  # the glide-length table (ticks)
FRAME = 100 / 60  # ticks per 60 Hz frame
SNAP = 64.0
MAX_EXTRAPOLATION = 100
PHASES = ["stationary", "straight", "turning", "thrusting", "weave"]
ENCODINGS = ["classic", "posext", "rate"]
ENC_NAMES = {
    "classic": "original 0x28",
    "posext": "POS_EXT",
    "rate": "POS_EXT + position_rate",
}
PROFILE_NAMES = {
    "p0": "0 ms",
    "p40": "40 ms ±5",
    "p100": "100 ms ±20, 1% loss",
    "p180": "180 ms ±40, 3% loss",
}


def pct(xs, p):
    if not xs:
        return None
    s = sorted(xs)
    k = max(0, min(len(s) - 1, math.ceil(p / 100 * len(s)) - 1))
    return s[k]


def wilson(k, n, z=1.96):
    """95% interval for a proportion k/n, in percent."""
    if n == 0:
        return (0.0, 0.0)
    p = k / n
    d = 1 + z * z / n
    c = p + z * z / (2 * n)
    r = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n))
    return (max(0.0, 100 * (c - r) / d), min(100.0, 100 * (c + r) / d))


def paired(a, b, z=1.96):
    """Mean of b - a over paired 0/1 outcomes, with a 95% interval, in percent."""
    n = len(a)
    if n < 2:
        return (0.0, 0.0, 0.0)
    d = [y - x for x, y in zip(a, b)]
    m = sum(d) / n
    sd = math.sqrt(sum((v - m) ** 2 for v in d) / (n - 1))
    h = z * sd / math.sqrt(n)
    return (100 * m, 100 * (m - h), 100 * (m + h))


def fmt3(xs):
    if not xs:
        return "–"
    return "/".join(f"{pct(xs, p):.0f}" for p in (50, 95, 99))


class Trace:
    def __init__(self, path, replay_path):
        self.me = None
        self.selfs = []  # (us, x, y, xs, ys, phase)
        self.ins = []  # (us, bits)
        # per input line: index into tx of the first packet written after it
        self.ins_tx = []
        self.warps = []
        self.tx = []  # (us, x, y, xs, ys, rot, time, weapon)
        self.rx = []  # (us, pid, x, y, xs, ys, rot, stamp, weapon, now[, uplink])
        self.deaths = []  # (us, killer)
        self.kills = []  # (us, killer, killed)
        for line in open(path):
            f = line.rstrip("\n").split(",")
            k = f[0]
            if k == "me":
                self.me = int(f[1])
            elif k == "self":
                v = list(map(int, f[1:]))
                self.selfs.append((v[0], v[2], v[3], v[4], v[5], v[8]))
            elif k == "in":
                self.ins.append((int(f[1]), int(f[2])))
                self.ins_tx.append(len(self.tx))
            elif k == "warp":
                self.warps.append(int(f[1]))
            elif k == "tx":
                self.tx.append(tuple(map(int, f[1:])))
            elif k == "rx":
                self.rx.append(tuple(map(int, f[1:])))
            elif k == "death":
                self.deaths.append((int(f[1]), int(f[2])))
            elif k == "kill":
                self.kills.append(tuple(map(int, f[1:])))
        self.replay = []  # per rx: (frame, pushed, release, age)
        for line in open(replay_path):
            f = list(map(int, line.split(",")))
            self.replay.append(tuple(f[1:]))
        self.self_t = [s[0] for s in self.selfs]
        self.tx_t = [t[0] for t in self.tx]

    def true_at(self, us):
        """Where the ship really was at wall time us (between ticks: the
        earlier tick)."""
        i = bisect.bisect_right(self.self_t, us) - 1
        if i < 0:
            return None
        s = self.selfs[i]
        return (s[1], s[2], s[3], s[4], s[5])

    def near_warp(self, us, before=200_000, after=1_000_000):
        return any(w - before <= us <= w + after for w in self.warps)


class Proxy:
    def __init__(self, path):
        self.up = []  # (in, out)
        self.down = []
        for line in list(open(path))[1:]:
            d, _, i, o = line.strip().split(",")
            (self.up if d == "up" else self.down).append((int(i), int(o)))
        self.up.sort()
        self.down_by_out = sorted(r for r in self.down if r[1] >= 0)
        self.up_in = [r[0] for r in self.up]
        self.down_out = [r[1] for r in self.down_by_out]

    def up_for(self, us):
        """The datagram a client sent at wall time us."""
        i = bisect.bisect_left(self.up_in, us - 500)
        if i < len(self.up) and self.up[i][0] - us < 3000:
            return self.up[i]
        return None

    def down_for(self, us):
        """The last datagram delivered to the client by wall time us."""
        i = bisect.bisect_right(self.down_out, us) - 1
        if i >= 0 and us - self.down_out[i] < 3000:
            return self.down_by_out[i]
        return None


class Display:
    """Where a viewer draws another ship over time: each released report is
    carried forward by its age along its velocity, and a correction under 64
    pixels glides in over LERP_TICKS (oss-sim `set_remote_state`); walls are
    ignored. Sampled every tick from the first release."""

    def __init__(self, viewer, pid, lerp_ticks=LERP_TICKS, true_age=None):
        """`true_age`, if given, maps an rx index to the report's real age
        in ticks at release, used in place of the age the client works out
        (what if the age were right)."""
        rel = []
        for i, r in enumerate(viewer.rx):
            if r[1] != pid:
                continue
            frame, pushed, release, age = viewer.replay[i]
            if pushed != i or release < 0:
                continue
            if true_age is not None:
                if i not in true_age:
                    continue
                age = true_age[i]
            rel.append((release, age, viewer.rx[i]))
        rel.sort()
        self.t0 = None
        self.pos = []  # (x, y, vx, vy) per tick
        self.weapon_spawn = {}  # rx index -> spawn (us, x, y, vx, vy)
        if not rel:
            return
        self.t0 = rel[0][0]
        end = rel[-1][0] + 1_000_000
        x = y = vx = vy = lx = ly = 0.0
        lerp = 0
        j = 0
        started = False
        last = None  # tick of the previous report applied
        t = self.t0
        while t <= end:
            while j < len(rel) and rel[j][0] <= t:
                _, age, r = rel[j]
                a = min(age, MAX_EXTRAPOLATION)
                rvx, rvy = r[4] / 1000.0, r[5] / 1000.0
                tx, ty = r[2] + rvx * a, r[3] + rvy * a
                if r[2] < 0:
                    j += 1
                    continue
                dx, dy = tx - x, ty - y
                tick = (t - self.t0) // 10_000
                if isinstance(lerp_ticks, tuple):
                    lo, hi = lerp_ticks
                    g = hi if last is None else max(lo, min(hi, tick - last))
                else:
                    g = lerp_ticks
                last = tick
                if not started or abs(dx) >= SNAP or abs(dy) >= SNAP or not g:
                    x, y, lerp = tx, ty, 0
                    started = True
                else:
                    lx, ly, lerp = dx / g, dy / g, g
                vx, vy = rvx, rvy
                j += 1
            self.pos.append((x, y, vx, vy))
            x += vx
            y += vy
            if lerp:
                x += lx
                y += ly
                lerp -= 1
            t += 10_000

    def at(self, us):
        if self.t0 is None or us < self.t0:
            return None
        k = int((us - self.t0) // 10_000)
        return self.pos[k] if k < len(self.pos) else None


class _PhaseClock:
    """A clock that only steps (Clock): its tick n started at wall time
    (n + offset) * 10 ms + phase. A time sync moves the clock by whole
    ticks, so the phase (under 10 ms) is fixed for the run and only the
    whole-tick offset changes. Each `rx` line records the tick (`now`) at a
    wall time. The phase is the one that keeps every line's offset steadiest
    (a wrong one makes it flicker between two values), and the offset is
    then taken per line and smoothed over five."""

    def __init__(self, trace):
        s = [rx[0] - rx[9] * 10_000 for rx in trace.rx]
        self.at = [rx[0] for rx in trace.rx]

        def offsets(phase):
            return [(v - phase) // 10_000 for v in s]

        def changes(offs):
            return sum(1 for x, y in zip(offs, offs[1:]) if x != y)

        def smooth(offs):
            out = []
            for i in range(len(offs)):
                w = sorted(offs[max(0, i - 2) : i + 3])
                out.append(w[len(w) // 2])
            return out

        # to 0.1 ms, then exactly: the earliest any line was read in its tick
        coarse = min(range(0, 10_000, 100), key=lambda ph: changes(offsets(ph)))
        raw = offsets(coarse)
        steady = [v - o * 10_000 for v, o, m in zip(s, raw, smooth(raw)) if o == m]
        self.phase = min(steady) if steady else coarse
        raw = offsets(self.phase)
        self.offs = smooth(raw)
        self.steps = changes(self.offs)
        # lines whose own offset the smoothing overruled: a handful near
        # tick edges on a clock that only steps, many on a slewed one
        self.misfit = sum(1 for x, y in zip(raw, self.offs) if x != y)

    def _off(self, us):
        return self.offs[max(0, bisect.bisect_right(self.at, us) - 1)]

    def tick(self, us):
        """The bot's tick at wall time us."""
        return (us - self.phase) // 10_000 - self._off(us)

    def start(self, tick, us):
        """When the bot's tick started, on its clock as it was at us."""
        return (tick + self._off(us)) * 10_000 + self.phase


class _EnvelopeClock:
    """A slewed clock (Clock): tick n started at wall time
    n * 10 ms + start, where `start` (the wall time of tick 0) moves by
    whole ticks when a time sync steps the clock, and by a few ms at a time
    when it is slewed (oss-core keeps the offset in ms since oss-core#43).

    Each `rx` line records the tick (`now`) at a wall time, so wall - now *
    10 ms lies in [start, start + 10 ms): its lower envelope is `start`. Per
    line, the envelope is taken over the 2.5 s before it and the 2.5 s after
    it. Across a step or a slew, one of the two is too low (by the move),
    never too high, so the line takes the higher of the two that is
    not above its own value."""

    WINDOW = 2_500_000

    def __init__(self, trace):
        self.at = [rx[0] for rx in trace.rx]
        s = [rx[0] - rx[9] * 10_000 for rx in trace.rx]
        n = len(s)

        def envelope(order):
            # rolling minimum over lines within WINDOW, walking in `order`
            out = [0] * n
            win = []  # (index) monotonic deque of increasing s
            lo = 0
            idx = list(order)
            for k, i in enumerate(idx):
                while win and s[win[-1]] >= s[i]:
                    win.pop()
                win.append(i)
                while abs(self.at[idx[lo]] - self.at[i]) > self.WINDOW:
                    if win[0] == idx[lo]:
                        win.pop(0)
                    lo += 1
                out[i] = s[win[0]]
            return out

        back = envelope(range(n))
        fwd = envelope(range(n - 1, -1, -1))

        # A window of few lines (at the run's ends) puts its envelope up to
        # a tick too high; use it only when it holds 30 lines or more.
        def count(i, step):
            k = i
            while 0 <= k + step < n and abs(self.at[k + step] - self.at[i]) <= self.WINDOW:
                k += step
            return abs(k - i) + 1

        rough = []
        for i in range(n):
            ok = [
                c
                for c, m in ((back[i], count(i, -1)), (fwd[i], count(i, 1)))
                if c <= s[i] and m >= 30
            ]
            rough.append(max(ok) if ok else min(back[i], fwd[i]))

        # Near a move one window has few lines, so `rough` is noisy there.
        # Split the run where it moves 1 ms from a stretch's first value, take each stretch's
        # own envelope, and join neighbouring stretches whose envelopes are
        # closer than the higher one's likely error, keeping the longer
        # one's (so joins cannot creep across a move): k lines read at random
        # points in a tick leave their minimum above the tick's start by
        # more than 40 ms / (k + 1) about one time in 50. Never closer than
        # 1.5 ms (a slew too small to matter).
        def floor(vals):
            # the lowest value, past a few stray low ones: a line from the
            # neighbouring stretch can sit a few ms below this one's start,
            # where the next lowest are packed tight above it
            v = sorted(vals)
            gap = max(1_000, 40_000 // (len(v) + 1))
            k = 0
            while k < min(3, len(v) // 20) and v[k + 1] - v[k] > gap:
                k += 1
            return v[k]

        segs = []
        i = 0
        while i < n:
            j = i + 1
            while j < n and abs(rough[j] - rough[i]) < 1_000:
                j += 1
            segs.append([i, j, floor(s[i:j])])
            i = j
        merged = True
        while merged:
            merged = False
            for k in range(len(segs) - 1):
                hi = segs[k] if segs[k][2] > segs[k + 1][2] else segs[k + 1]
                near = max(1_500, 40_000 // (hi[1] - hi[0] + 1))
                if abs(segs[k][2] - segs[k + 1][2]) < near:
                    a, b = segs[k], segs.pop(k + 1)
                    big = a if a[1] - a[0] >= b[1] - b[0] else b
                    segs[k] = [a[0], b[1], big[2]]
                    merged = True
                    break
        self.starts = [0] * n
        for i, j, m in segs:
            for k in range(i, j):
                self.starts[k] = m
        # whole-tick moves: the start changing by half a tick or more
        self.steps = sum(
            1 for x, y in zip(self.starts, self.starts[1:]) if abs(y - x) >= 5_000
        )

    def _start(self, us):
        if not self.starts:
            return 0
        return self.starts[max(0, bisect.bisect_right(self.at, us) - 1)]

    def tick(self, us):
        """The bot's tick at wall time us."""
        return (us - self._start(us)) // 10_000

    def start(self, tick, us):
        """When the bot's tick started, on its clock as it was at us."""
        return tick * 10_000 + self._start(us)


class Clock:
    """A bot's own server clock, as it ran. Before oss-core#43 a time sync
    moved it by whole ticks at a fixed sub-tick phase (`_PhaseClock`); since
    then it is kept in ms and slewed by a few ms at a time, so its phase
    moves (`_EnvelopeClock`). The fixed-phase model is exact when it fits;
    when more than 1% of the lines disagree with it, the clock was slewed
    and the start is tracked instead. `steps` counts whole-tick moves."""

    def __init__(self, trace):
        c = _PhaseClock(trace)
        if c.misfit > len(trace.rx) // 100:
            c = _EnvelopeClock(trace)
        self.model = c
        self.steps = c.steps

    def tick(self, us):
        """The bot's tick at wall time us."""
        return self.model.tick(us)

    def start(self, tick, us):
        """When the bot's tick started, on its clock as it was at us."""
        return self.model.start(tick, us)


def match_rx(sender, receiver):
    """Pairs each update the receiver decoded from the sender with the
    packet the sender sent: same content, sent before it arrived, the one
    whose send time is closest under the update's stamp."""
    by_key = defaultdict(list)
    for t in sender.tx:
        by_key[t[1:6] + (t[7],)].append(t)
    pairs = []
    for i, r in enumerate(receiver.rx):
        if r[1] != sender.me:
            continue
        cands = [
            t
            for t in by_key.get(r[2:7] + (r[8],), [])
            if r[0] - 3_000_000 < t[0] <= r[0]
        ]
        if not cands:
            continue
        # stamp - send time is the uplink in ticks, so >= 0 (allow -2 for
        # clock sync)
        best = min(cands, key=lambda t: (r[7] - t[6] < -2, abs(r[7] - t[6])))
        pairs.append((best, i, r))
    return pairs


def intercept(rx, ry, wx, wy, speed):
    """Time for a projectile at speed from the origin to meet a target at
    (rx, ry) moving at (wx, wy), relative; None if it never can."""
    a = wx * wx + wy * wy - speed * speed
    b = 2 * (rx * wx + ry * wy)
    c = rx * rx + ry * ry
    if abs(a) < 1e-9:
        return -c / b if b < 0 else None
    disc = b * b - 4 * a * c
    if disc < 0:
        return None
    roots = [(-b - math.sqrt(disc)) / (2 * a), (-b + math.sqrt(disc)) / (2 * a)]
    roots = [t for t in roots if t > 0]
    return min(roots) if roots else None


def first_contact(bullet, target, ticks):
    """Whether a bullet (x, y, vx, vy at tick 0) comes within RADIUS of
    target(k) (the target at tick k) in `ticks` ticks."""
    bx, by, bvx, bvy = bullet
    for k in range(int(ticks)):
        p = target(k)
        if p is None:
            return False
        if math.hypot(bx + bvx * k - p[0], by + bvy * k - p[1]) <= RADIUS:
            return True
    return False


def analyse_run(run):
    a = Trace(os.path.join(run, "a.csv"), os.path.join(run, "a.replay.csv"))
    b = Trace(os.path.join(run, "b.csv"), os.path.join(run, "b.replay.csv"))
    pa = Proxy(os.path.join(run, "proxy-a.csv"))
    pb = Proxy(os.path.join(run, "proxy-b.csv"))
    st = defaultdict(list)
    counts = defaultdict(int)
    rng = random.Random(7)
    hits = defaultdict(lambda: defaultdict(int))
    clocks = {a: Clock(a), b: Clock(b)}
    for (s, ps), (r, pr) in (((a, pa), (b, pb)), ((b, pb), (a, pa))):
        # input -> send: a player's input comes at no particular moment, so
        # every simulation tick counts as one: the wait from that tick until
        # the next packet, which carries what the tick did
        for us in s.self_t:
            k = bisect.bisect_left(s.tx_t, us)
            if k < len(s.tx_t):
                st["input → packet sent"].append((s.tx_t[k] - us) / 1000)
        # a change of the steering controls (thrust, reverse, left, right)
        # -> the next packet. The bot writes a step's input line before the
        # packet that step sends, so the first packet after it in the trace is
        # the one that carries the change. The change is stamped at its tick's
        # start on the session's clock, which since oss-core#43 is slewed and
        # can sit a few ms off the wall clock that stamps the packet: matching
        # by time instead would skip a packet of the same step and count the
        # next one, a whole send interval later (oss-client#118).
        prev = 0
        for (us, bits), k in zip(s.ins, s.ins_tx):
            if (bits ^ prev) & 0xF:
                if k < len(s.tx_t):
                    st["steering change → packet sent"].append(max(0, s.tx_t[k] - us) / 1000)
            prev = bits
        disp = Display(r, s.me)
        view_of_shooter = disp
        shooter_view = Display(s, r.me)
        # what if: the age were right; there were no glide; both
        real = {}
        for t, i, rx in match_rx(r, s):
            rel = s.replay[i][2]
            if rel >= 0:
                real[i] = round((rel - t[0]) / 10_000)
        whatif = {
            "true age": Display(s, r.me, true_age=real),
            "no glide": Display(s, r.me, lerp_ticks=0),
            "true age, no glide": Display(s, r.me, lerp_ticks=0, true_age=real),
        }
        # glide length, with the true age: aim error at a moving target at
        # each shot, and per 60 Hz frame the drawn movement that is not the
        # ship's own velocity (a visible step; snaps of 64 px or more are
        # left out, as every length snaps them)
        glides = {g: Display(s, r.me, lerp_ticks=g, true_age=real) for g in GLIDES}
        for g, view in glides.items():
            f = 0.0
            while f + FRAME < len(view.pos) - 1:
                k0, k1 = int(f), int(f + FRAME)
                x0, y0, vx, vy = view.pos[k0]
                x1, y1, _, _ = view.pos[k1]
                step = math.hypot(x1 - x0 - vx * (k1 - k0), y1 - y0 - vy * (k1 - k0))
                if step < SNAP:
                    counts[f"glide {g}: frames"] += 1
                    counts[f"glide {g}: steps"] += step >= 2
                f += FRAME
        for t, i, rx in match_rx(s, r):
            if r.near_warp(rx[0]) or s.near_warp(t[0]):
                continue
            frame, pushed, release, age = r.replay[i]
            counts["updates"] += 1
            weapon = t[7] != 0
            up = ps.up_for(t[0])
            down = pr.down_for(rx[0])
            if up and up[1] >= 0 and down:
                st["sent → zone receives"].append((up[1] - t[0]) / 1000)
                st["zone receives → zone sends"].append((down[0] - up[1]) / 1000)
                st["zone sends → receiver gets"].append((down[1] - down[0]) / 1000)
                st["receiver gets → decoded"].append((rx[0] - down[1]) / 1000)
            if frame >= 0:
                st["decoded → frame picks up"].append((frame - rx[0]) / 1000)
            if pushed == -2 and weapon:
                # the position was stale, but its weapon was fired late
                counts["superseded in a frame"] += 1
                counts["weapons fired late"] += 1
                st["weapon: fired → drawn"].append((release - t[0]) / 1000)
            elif pushed != i:
                counts["superseded in a frame"] += 1
                if weapon:
                    counts["weapons superseded"] += 1
            elif release >= 0:
                st["frame → jitter buffer releases"].append((release - frame) / 1000)
                st["sent → drawn (end to end)"].append((release - t[0]) / 1000)
                if weapon:
                    st["weapon: fired → drawn"].append((release - t[0]) / 1000)
            if weapon:
                counts["weapons received"] += 1
            # how far the age the client extrapolates by falls short of the
            # report's real age (ticks -> ms)
            if pushed == i and release >= 0:
                true_age_ms = (release - t[0]) / 1000
                st["age short of real age"].append(true_age_ms - age * 10)
                # the same on the two clients' own tick grids: from the
                # sender's tick the report was made at to the receiver's
                # tick it is placed at, against the ticks it is carried
                # forward by on the receiver's clock. This leaves out the
                # frame's time past its tick (0-10 ms, shared by everything
                # drawn), so what remains is the clocks and the zone.
                tick = clocks[r].tick(release)
                carried = max(0, tick - rx[7]) + (rx[10] if len(rx) > 10 else 0)
                made = clocks[s].start(t[6], t[0])
                placed = clocks[r].start(tick, release)
                st["age short, on the clients' ticks"].append(
                    (placed - made) / 1000 - carried * 10
                )
        counts["weapons fired"] += sum(1 for t in s.tx if t[7] != 0)
        # death report -> others see the kill
        for us, killer in s.deaths:
            seen = [k for k in r.kills if k[2] == s.me and k[0] >= us]
            if seen:
                st["death reported → others see kill"].append((seen[0][0] - us) / 1000)
        # shots: where the shooter saw the target, and who calls the hit
        weapon_rx = {}
        for t, i, rx in match_rx(s, r):
            if t[7] != 0:
                weapon_rx[t[0]] = i
        for t in s.tx:
            if t[7] == 0 or s.near_warp(t[0]) or r.near_warp(t[0]):
                continue
            tf = t[0]
            seen = shooter_view.at(tf)
            truth = r.true_at(tf)
            me = s.true_at(tf)
            if not seen or not truth or not me:
                continue
            phase = PHASES[truth[4]]
            err = math.hypot(seen[0] - truth[0], seen[1] - truth[1])
            st[f"shot: error, {phase}"].append(err)
            st["shot: error, all"].append(err)
            if phase != "stationary":
                st["moving: error, now"].append(err)
                for g, view in glides.items():
                    v = view.at(tf)
                    if v:
                        st[f"glide {g}: error"].append(
                            math.hypot(v[0] - truth[0], v[1] - truth[1])
                        )
                for name, view in whatif.items():
                    v = view.at(tf)
                    if v:
                        st[f"moving: error, {name}"].append(
                            math.hypot(v[0] - truth[0], v[1] - truth[1])
                        )
            # aim (in the shooter's view, leading the target), then off by a
            # random lateral offset of up to 3 radii
            svx, svy = me[2] / 1000, me[3] / 1000
            relx, rely = seen[0] - me[0], seen[1] - me[1]
            tau = intercept(relx, rely, seen[2] - svx, seen[3] - svy, BULLET)
            if tau is None or tau > ALIVE:
                continue
            ax, ay = relx + (seen[2] - svx) * tau, rely + (seen[3] - svy) * tau
            n = math.hypot(ax, ay) or 1.0
            off = rng.uniform(-3, 3) * RADIUS
            ax, ay = ax - ay / n * off, ay + ax / n * off
            n = math.hypot(ax, ay) or 1.0
            bvx, bvy = ax / n * BULLET + svx, ay / n * BULLET + svy

            def disp_target(k, tf=tf):
                return shooter_view.at(tf + k * 10_000)

            def true_target(k, us):
                p = r.true_at(us + k * 10_000)
                return p and (p[0], p[1])

            life = min(ALIVE, tau * 3 + 50)
            shooter_hit = first_contact((me[0], me[1], bvx, bvy), disp_target, life)
            truth_hit = first_contact(
                (me[0], me[1], bvx, bvy), lambda k: true_target(k, tf), life
            )
            # the victim's client: the shot appears when its report is
            # released, at the shooter's drawn position, not advanced
            i = weapon_rx.get(tf)
            victim_hit = victim_fix = False
            if i is not None:
                frame, pushed, release, age = r.replay[i]
                if pushed in (i, -2) and release >= 0:
                    origin = view_of_shooter.at(release)
                    if origin:
                        victim_hit = first_contact(
                            (origin[0], origin[1], bvx, bvy),
                            lambda k: true_target(k, release),
                            life,
                        )
                    el = (release - tf) / 10_000
                    victim_fix = first_contact(
                        (me[0] + bvx * el, me[1] + bvy * el, bvx, bvy),
                        lambda k: true_target(k, release),
                        max(0, life - el),
                    )
            for tag in (phase, "all"):
                h = hits[tag]
                h["shots"] += 1
                h["shooter hit"] += shooter_hit
                h["truth hit"] += truth_hit
                h["victim hit"] += victim_hit
                h["shooter hit, victim miss"] += shooter_hit and not victim_hit
                h["shooter miss, victim hit"] += victim_hit and not shooter_hit
                h["fix: shooter hit, victim miss"] += shooter_hit and not victim_fix
                h["fix: shooter miss, victim hit"] += victim_fix and not shooter_hit
                h.setdefault("pairs", []).append(
                    (shooter_hit != victim_hit, shooter_hit != victim_fix)
                )
    return st, counts, hits


STAGES = [
    "input → packet sent",
    "steering change → packet sent",
    "sent → zone receives",
    "zone receives → zone sends",
    "zone sends → receiver gets",
    "receiver gets → decoded",
    "decoded → frame picks up",
    "frame → jitter buffer releases",
    "sent → drawn (end to end)",
    "age short of real age",
    "age short, on the clients' ticks",
    "weapon: fired → drawn",
    "death reported → others see kill",
]


def test_clock():
    """Clock reads the right tick on synthetic clocks that step by whole
    ticks either way (an old-style time sync) or not at all, away from the
    step and from tick edges; and on clocks that slew by a few ms at 2%, as
    oss-core's does, where it also counts no steps."""

    class Fake:
        pass

    base, at_step = 10**12, 10**12 + 7_500_000
    for step in (1, -1, 2, 0):
        for run in range(100):
            rng = random.Random(run * 7 + step)
            phase = rng.randrange(10_000)

            def true_tick(us):
                return (us - phase) // 10_000 + (step if us >= at_step else 0)

            fake, at = Fake(), base
            fake.rx = []
            while at < base + 15_000_000:
                at += rng.randrange(5_000, 60_000)
                fake.rx.append((at,) + (0,) * 8 + (true_tick(at),))
            clock = Clock(fake)
            for us in range(base + 100_000, base + 15_000_000, 37_000):
                if abs(us - at_step) < 200_000 or (us - phase) % 10_000 < 200:
                    continue
                assert clock.tick(us) == true_tick(us), (step, run, us - at_step)
            assert clock.steps == (step != 0), (step, run, clock.steps)
    # slewing, as oss-core's clock does: every 5 s the start moves by 2-4 ms
    # either way, 1 ms per 50 ms. Away from tick edges and the half second
    # after each move, nearly every read is right and no step is counted.
    bad = total = steps = 0
    for run in range(100):
        rng = random.Random(1000 + run)
        phase = rng.randrange(10_000)
        moves = []
        t = base + 5_000_000
        while t < base + 30_000_000:
            moves.append((t, rng.choice((-4, -3, -2, 2, 3, 4)) * 1_000))
            t += 5_000_000

        def start_at(us):
            st = phase
            for t0, d in moves:
                if us > t0:
                    done = min(abs(d), (us - t0) // 50_000 * 1_000)
                    st += done if d > 0 else -done
            return st

        def slewed_tick(us):
            return (us - start_at(us)) // 10_000

        fake, at = Fake(), base
        fake.rx = []
        while at < base + 30_000_000:
            at += rng.randrange(5_000, 60_000)
            fake.rx.append((at,) + (0,) * 8 + (slewed_tick(at),))
        clock = Clock(fake)
        steps += clock.steps
        for us in range(base + 600_000, base + 29_000_000, 37_000):
            edge = (us - start_at(us)) % 10_000
            if edge < 300 or edge > 9_700 or any(t0 <= us < t0 + 500_000 for t0, _ in moves):
                continue
            total += 1
            bad += clock.tick(us) != slewed_tick(us)
    assert bad < total // 20, (bad, total)
    assert steps <= 10, steps
    print("Clock: ok")


def main():
    if sys.argv[1] == "--test-clock":
        test_clock()
        return
    work = sys.argv[1]
    results = {}
    for enc in ENCODINGS:
        for prof in PROFILE_NAMES:
            run = os.path.join(work, enc, prof)
            if os.path.exists(os.path.join(run, "a.replay.csv")):
                results[(enc, prof)] = analyse_run(run)
    encs = [e for e in ENCODINGS if any(k[0] == e for k in results)]
    print("Milliseconds, p50/p95/p99, both directions pooled.\n")
    for prof, pname in PROFILE_NAMES.items():
        if not any(k[1] == prof for k in results):
            continue
        print(f"### {pname}\n")
        print("| stage | " + " | ".join(ENC_NAMES[e] for e in encs) + " |")
        print("|---|" + "---|" * len(encs))
        for stage in STAGES:
            cells = [fmt3(results[(e, prof)][0][stage]) if (e, prof) in results else "–" for e in encs]
            print(f"| {stage} | " + " | ".join(cells) + " |")
        cells = []
        for e in encs:
            c = results.get((e, prof), (None, {}, None))[1]
            u = c.get("updates", 0)
            cells.append(
                f"{c.get('superseded in a frame', 0)}/{u} updates, "
                f"{c.get('weapons superseded', 0)}/{c.get('weapons received', 0)} weapons lost, "
                f"{c.get('weapons fired late', 0)} fired late"
            )
        print("| superseded in one frame (never drawn) | " + " | ".join(cells) + " |")
        print()
    print("### Shots: where the shooter saw the target (pixels, p50/p95/p99)\n")
    print("| profile | encoding | " + " | ".join(PHASES) + " | all |")
    print("|---|---|" + "---|" * (len(PHASES) + 1))
    for (enc, prof), (st, _, _) in results.items():
        cells = [fmt3(st[f"shot: error, {p}"]) for p in PHASES + ["all"]]
        print(f"| {PROFILE_NAMES[prof]} | {ENC_NAMES[enc]} | " + " | ".join(cells) + " |")
    print()
    print("### What if: where the shooter saw a moving target (pixels, p50/p95/p99)\n")
    wcols = ["now", "true age", "no glide", "true age, no glide"]
    print("| profile | encoding | " + " | ".join(wcols) + " |")
    print("|---|---|" + "---|" * len(wcols))
    for (enc, prof), (st, _, _) in results.items():
        cells = [fmt3(st[f"moving: error, {c}"]) for c in wcols]
        print(f"| {PROFILE_NAMES[prof]} | {ENC_NAMES[enc]} | " + " | ".join(cells) + " |")
    print()
    print("### Glide length: aim error at a moving target vs visible steps (true age)\n")
    print(
        "Error in pixels, p50/p95/p99, at the shooter's shots; steps: share of "
        "60 Hz frames where the drawn ship moves 2 px or more beyond its own "
        "velocity (thrust changes count too, so it never reaches 0).\n"
    )
    print("| profile | encoding | glide (ticks; 6–20 follows the report interval) | aim error | frames with a step ≥ 2 px |")
    print("|---|---|---|---|---|")
    for (enc, prof), (st, c, _) in results.items():
        for g in GLIDES:
            n = c.get(f"glide {g}: frames", 0)
            share = f"{100 * c.get(f'glide {g}: steps', 0) / n:.2f}%" if n else "–"
            print(
                f"| {PROFILE_NAMES[prof]} | {ENC_NAMES[enc]} | {'–'.join(map(str, g)) if isinstance(g, tuple) else g} | "
                f"{fmt3(st[f'glide {g}: error'])} | {share} |"
            )
    print()
    print("### Shots: who calls the hit (percent of shots, 95% interval)\n")
    cols = [
        "shooter hit",
        "victim hit",
        "truth hit",
        "shooter hit, victim miss",
        "shooter miss, victim hit",
        "fix: shooter hit, victim miss",
        "fix: shooter miss, victim hit",
    ]
    print("| profile | encoding | target | shots | " + " | ".join(cols) + " |")
    print("|---|---|---|---|" + "---|" * len(cols))
    for (enc, prof), (_, _, hits) in results.items():
        for tag in PHASES + ["all"]:
            h = hits.get(tag)
            if not h or not h["shots"]:
                continue
            n = h["shots"]
            cells = []
            for c in cols:
                lo, hi = wilson(h[c], n)
                cells.append(f"{100 * h[c] / n:.1f} ({lo:.1f}–{hi:.1f})")
            print(
                f"| {PROFILE_NAMES[prof]} | {ENC_NAMES[enc]} | {tag} | {n} | "
                + " | ".join(cells)
                + " |"
            )
    print()
    print("### Shots: shooter and victim disagree, now and with the fix (paired)\n")
    print(
        "Each shot is scored both ways, so the change is a paired difference "
        "(percentage points, 95% interval).\n"
    )
    print("| profile | encoding | shots | disagree now | disagree with fix | change |")
    print("|---|---|---|---|---|---|")
    for (enc, prof), (_, _, hits) in results.items():
        h = hits.get("all")
        if not h or not h["shots"]:
            continue
        pairs = h["pairs"]
        n = len(pairs)
        now = [int(a) for a, _ in pairs]
        fix = [int(b) for _, b in pairs]
        cells = []
        for xs in (now, fix):
            lo, hi = wilson(sum(xs), n)
            cells.append(f"{100 * sum(xs) / n:.1f} ({lo:.1f}–{hi:.1f})")
        m, lo, hi = paired(now, fix)
        cells.append(f"{m:+.1f} ({lo:+.1f} to {hi:+.1f})")
        print(f"| {PROFILE_NAMES[prof]} | {ENC_NAMES[enc]} | {n} | " + " | ".join(cells) + " |")
    print()


if __name__ == "__main__":
    main()
