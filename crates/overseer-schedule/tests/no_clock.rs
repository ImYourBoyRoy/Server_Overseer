//! Purity is checked, not trusted: the calendar code has no clock and no I/O. Only `zone_jiff.rs` may touch the
//! machine (it reads the tz directory and asks the library for the computer's zone).

use std::fs;

#[test]
fn only_the_zone_adapter_touches_the_machine() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let banned = ["SystemTime", "Instant::now", "std::env", "std::fs", "std::process", "std::net", "tokio"];
    let mut checked = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") || path.file_name().is_some_and(|n| n == "zone_jiff.rs") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        // Comments may mention these words; code may not.
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for word in banned {
                assert!(!code.contains(word), "{}:{} uses {word}", path.display(), n + 1);
            }
        }
        checked += 1;
    }
    assert!(checked >= 10, "the source files were found ({checked})");
}
