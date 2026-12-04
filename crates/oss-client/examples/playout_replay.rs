//! Replays the position updates an `oss-bot --trace` received through the
//! client's own jitter buffer, frame by frame, as the graphical client would
//! have handled them (docs/latency-audit.md).
//!
//! ```text
//! cargo run --release -p oss-client --example playout_replay -- [--coalesce] TRACE [FPS] [auto|off|<ms>]
//! ```
//!
//! The client handles the network once a frame: everything that arrived
//! since the last frame is decoded, each decoded update (unless older than
//! one the session already has from that player) raises a `PlayerMoved`
//! event carrying it, and the client pushes each into the buffer, then
//! releases what is due and draws. This replays exactly that against a frame
//! clock of FPS frames a second (default 60), so an update that arrives
//! between frames waits for the next one.
//!
//! The frame clock runs 0.1% slow against the trace's (59.94 for 60), as a
//! display's does against the zone's: the two are not locked. Senders report
//! on whole ticks, often a whole number of frames apart (a classic zone's
//! 200 ms is 12 frames at 60 Hz), so a frame clock locked to the trace would
//! put every report at the same point in a frame for a whole run, set by
//! when the run started: one run would wait most of a frame for every report
//! and the next almost none (oss-client#98). The drift sweeps that point
//! through a whole frame about every 17 s of trace.
//!
//! `--coalesce` replays the client as it was before oss-client#84, which
//! pushed the player's *newest* position for every event, so two updates
//! from one player in one frame were pushed as the newer one twice (how the
//! figures in docs/latency-audit.md were measured).
//!
//! It prints CSV on stdout, one line per `rx` line of the trace, in order:
//! `rx,frame_us,pushed,release_us,age`, where `rx` numbers the trace's `rx`
//! lines from 0, `frame_us` is the frame that handled it, `pushed` is the
//! `rx` whose position was pushed for it (itself; with `--coalesce`, maybe a
//! newer one from the same frame; -1 if the session dropped it as older than
//! one it had; -2 if it dropped the position but raised the update's weapon
//! as a `LateWeapon`, which the client fires at once, oldest-copy-only, as
//! it has since oss-client#85), and
//! `release_us` / `age` (ticks) say when the pushed position left the buffer
//! and how far the client carries it forward (its age by the zone's stamp
//! plus the sender's relayed uplink, as the client does since oss-client#79)
//! (-1 if never, or not by that line's own push). For a late weapon (-2),
//! `release_us` is the frame that fired it and `age` its age then.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};

use oss_client::playout::{Mode, Playout};

struct Rx {
    at: i64,
    pid: i16,
    stamp: u32,
    now: u32,
    /// The sender's relayed uplink (ticks), which the client adds to the age
    /// it carries a report forward by (oss-client#79); 0 in an older trace.
    uplink: u32,
    /// The weapon word, 0 for none.
    weapon: u32,
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let coalesce = args.first().is_some_and(|a| a == "--coalesce");
    if coalesce {
        args.remove(0);
    }
    let Some(path) = args.first() else {
        eprintln!("usage: playout_replay [--coalesce] TRACE [FPS] [auto|off|<ms>]");
        std::process::exit(2);
    };
    let fps: f64 = args.get(1).and_then(|f| f.parse().ok()).unwrap_or(60.0);
    let mode = match args.get(2).map(String::as_str) {
        None | Some("auto") => Mode::default(),
        Some("off") => Mode::Off,
        Some(ms) => Mode::Fixed(ms.parse().expect("buffer: auto, off or milliseconds")),
    };
    let file = std::fs::File::open(path).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        std::process::exit(1);
    });
    let mut rx = Vec::new();
    for line in BufReader::new(file).lines() {
        let line = line.expect("reading the trace");
        let f: Vec<&str> = line.split(',').collect();
        if f[0] != "rx" || f.len() < 11 {
            continue;
        }
        rx.push(Rx {
            at: f[1].parse().expect("rx time"),
            pid: f[2].parse().expect("rx pid"),
            stamp: f[8].parse().expect("rx stamp"),
            now: f[10].parse().expect("rx now"),
            weapon: f[9].parse().expect("rx weapon"),
            uplink: f.get(11).map_or(0, |u| u.parse().expect("rx uplink")),
        });
    }
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let Some(first) = rx.first() else {
        return;
    };
    // The session's server clock at wall time `us`.
    let (at0, now0) = (first.at, first.now);
    let ticks = |us: i64| now0.wrapping_add(((us - at0).div_euclid(10_000)) as u32);
    // and in milliseconds, as the client's jitter buffer keeps time since
    // oss-client#82 (taking the first rx as falling on a tick)
    let clock_ms = |us: i64| {
        now0.wrapping_mul(10)
            .wrapping_add(((us - at0).div_euclid(1_000)) as u32)
    };
    // the frame period, 0.1% long so the frames drift against the trace
    let frame_us = 1e6 / fps * 1.001;

    let mut buffer: Playout<usize> = Playout::new(mode);
    // rx index -> (frame, pushed, release, age)
    let mut rows: Vec<(i64, i64, i64, i64)> = vec![(-1, -1, -1, -1); rx.len()];
    // which rx line pushed each item, so a release is booked to it
    let mut pushed_by: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut newest: HashMap<i16, (u32, usize)> = HashMap::new();
    // weapons raised so far, so a copy fires at most once
    let mut weapons_seen: std::collections::HashSet<(i16, u32, u32)> = Default::default();
    let mut next = 0;
    let first_frame = at0 + frame_us as i64;
    let mut frames = 0u64;
    let mut frame = first_frame;
    let end = rx.last().map_or(at0, |r| r.at) + 2_000_000;
    while frame <= end {
        let now = ticks(frame);
        let now_ms = clock_ms(frame);
        // decode everything that arrived by this frame
        let mut events = Vec::new();
        while next < rx.len() && rx[next].at <= frame {
            let r = &rx[next];
            rows[next].0 = frame;
            let older = newest
                .get(&r.pid)
                .is_some_and(|&(s, _)| (r.stamp.wrapping_sub(s) as i32) < 0);
            let new_weapon = r.weapon != 0 && weapons_seen.insert((r.pid, r.stamp, r.weapon));
            if !older {
                newest.insert(r.pid, (r.stamp, next));
                events.push(next);
            } else if new_weapon {
                // the client fires it this frame, from the shooter's ship
                rows[next].1 = -2;
                rows[next].2 = frame;
                rows[next].3 =
                    i64::from(now.wrapping_sub(r.stamp) as i32).max(0) + i64::from(r.uplink);
            }
            next += 1;
        }
        // one push per event: of the update itself, or (--coalesce) of the
        // player's newest position
        for i in events {
            let (stamp, item) = if coalesce {
                newest[&rx[i].pid]
            } else {
                (rx[i].stamp, i)
            };
            rows[i].1 = item as i64;
            pushed_by.entry(item).or_default().push(i);
            buffer.push_ms(rx[i].pid, stamp, now_ms, item);
        }
        for due in buffer.release_ms(now_ms) {
            for &i in pushed_by.get(&due.item).into_iter().flatten() {
                rows[i].2 = frame;
                rows[i].3 = i64::from(due.age + rx[due.item].uplink);
            }
        }
        frames += 1;
        frame = first_frame + (frames as f64 * frame_us) as i64;
    }
    for (i, (f, p, r, a)) in rows.iter().enumerate() {
        let _ = writeln!(out, "{i},{f},{p},{r},{a}");
    }
}
