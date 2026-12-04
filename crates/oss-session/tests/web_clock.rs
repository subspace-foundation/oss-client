//! std's clocks (`std::time::Instant::now`, `std::time::SystemTime::now`) panic
//! in a browser (`wasm32-unknown-unknown`). This crate uses `web_time`, which is
//! std's own types on native; this keeps it that way.

use std::path::Path;

/// Files allowed a std clock, with how many uses: native-only code.
const ALLOWED: &[(&str, &str, usize)] = &[
    // The desktop UDP link's clock.
    ("udp.rs", "std::time::Instant", 1),
    // A pack file's time in the folder cache.
    ("pack.rs", "std::time::SystemTime::now", 1),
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
            let n = text.matches(pattern).count();
            let allowed = ALLOWED
                .iter()
                .find(|(f, p, _)| *f == name && *p == pattern)
                .map_or(0, |a| a.2);
            if n > allowed {
                found.push(format!("{name}: {n} x {pattern} (allowed {allowed})"));
            }
        }
    }
    assert!(found.is_empty(), "use web_time instead: {found:#?}");
}
