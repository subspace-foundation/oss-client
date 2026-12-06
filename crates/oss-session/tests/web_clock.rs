//! std's clocks (`std::time::Instant::now`, `std::time::SystemTime::now`) panic
//! in a browser (`wasm32-unknown-unknown`). This crate uses `web_time`, which is
//! std's own types on native; this keeps it that way.

use std::path::Path;

/// Files allowed a std clock: native-only code.
const ALLOWED: &[(&str, &str)] = &[
    // The desktop UDP link's clock.
    ("udp.rs", "std::time::Instant"),
    // A file's time in the folder store (the desktop's caches).
    ("store.rs", "std::time::SystemTime::now"),
];

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read src") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Uses of std's clocks in `text`, per pattern: written out in full, or
/// imported (on their own or in a `std::time::{...}` group) and then called.
fn count(text: &str, pattern: &str) -> usize {
    let name = pattern.trim_start_matches("std::time::");
    let ty = name.split("::").next().unwrap_or(name);
    let mut n = text.matches(pattern).count();
    let imported = text.contains(&format!("std::time::{ty};"))
        || text.split("std::time::{").skip(1).any(|group| {
            group
                .split('}')
                .next()
                .unwrap_or("")
                .split(',')
                .any(|item| item.trim() == ty)
        });
    if imported {
        let bare = text.matches(name).count();
        let qualified = text.matches(&format!("::{name}")).count();
        n += bare - qualified;
    }
    n
}

#[test]
fn no_std_clock_outside_native_only_code() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("read");
        let name = file
            .strip_prefix(&src)
            .expect("under src")
            .to_string_lossy()
            .replace('\\', "/");
        for pattern in ["std::time::Instant", "std::time::SystemTime::now"] {
            let n = count(&text, pattern);
            if n > 0 && !ALLOWED.contains(&(name.as_str(), pattern)) {
                found.push(format!("{name}: {n} x {pattern}"));
            }
        }
    }
    assert!(found.is_empty(), "use web_time instead: {found:#?}");
}

#[test]
fn the_check_sees_every_way_of_writing_it() {
    let i = "std::time::Instant";
    let s = "std::time::SystemTime::now";
    assert_eq!(count("let t = std::time::Instant::now();", i), 1);
    assert_eq!(
        count("use std::time::Instant;\nlet t = Instant::now();", i),
        2
    );
    assert_eq!(
        count("use std::time::{Duration, Instant};\nInstant::now()", i),
        2
    );
    assert_eq!(count("use web_time::Instant;\nInstant::now()", i), 0);
    assert_eq!(
        count(
            "use std::time::{SystemTime, Duration};\nSystemTime::now()",
            s
        ),
        1
    );
    assert_eq!(
        count("use std::time::SystemTime;\nlet m: SystemTime;", s),
        0
    );
    assert_eq!(count("web_time::SystemTime::now()", s), 0);
}
