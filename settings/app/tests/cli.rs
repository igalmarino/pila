//! The command line: what `pila-settings --help` says, its man page says too
//! (`docs/pila-settings.1`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::Command;

/// Every option and environment variable of the usage is in the man page,
/// and every one the man page has is in the usage.
#[test]
fn the_man_page_has_what_the_usage_says() {
    let out = Command::new(env!("CARGO_BIN_EXE_pila-settings"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let usage = String::from_utf8(out.stdout).unwrap();
    let page = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/pila-settings.1"
    ))
    .unwrap();
    // The man page's dashes are escaped: \-\-config.
    let page = page.replace("\\-", "-");
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .filter(|w| {
                (w.starts_with('-') && w.len() > 1 && !w.starts_with("---"))
                    || (w.starts_with("PILA_") && w.len() > 5)
            })
            .map(str::to_string)
            .collect()
    };
    let in_usage = words(&usage);
    for word in &in_usage {
        assert!(words(&page).contains(word), "the man page lacks {word}");
    }
    // The man page's own entries: the line after each .TP of its OPTIONS
    // and ENVIRONMENT (the rest names pila's options too).
    let mut entries = String::new();
    let mut section = "";
    let mut after_tp = false;
    for line in page.lines() {
        if let Some(name) = line.strip_prefix(".SH ") {
            section = name.trim();
        } else if line.starts_with(".TP") {
            after_tp = true;
            continue;
        } else if after_tp && matches!(section, "OPTIONS" | "ENVIRONMENT") {
            entries.push_str(line);
            entries.push('\n');
        }
        after_tp = false;
    }
    assert!(entries.contains("--config"), "{entries}");
    for word in words(&entries) {
        assert!(
            in_usage.contains(&word),
            "the usage lacks {word} (man page)"
        );
    }
}
