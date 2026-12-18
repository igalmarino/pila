//! The docs name only code that exists: in `docs/ARCHITECTURE.md`,
//! `docs/MULTI_GPU.md`, the `CLAUDE.md`s, `CONTRIBUTING.md` and the comments
//! in `src/`, every file (`foo.rs`) and every path into Pila's code
//! (`module::item`, `Type::method`, `udev/draw.rs::idle_until`) in backticks.
//! An item after a module or a file is in that one's code (a module's: its
//! file's and its directory's); a type's, anywhere (impl blocks are spread).
//! Names of other projects (Smithay's, a protocol's) aren't checked: only
//! paths that start at one of Pila's modules or types.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                files_under(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Identifiers in `text`.
fn identifiers(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

/// `text` without its `//` comments (so a comment can't vouch for itself).
fn code_only(text: &str) -> String {
    text.lines()
        .map(|line| line.find("//").map_or(line, |at| &line[..at]))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What's between backticks in `text`.
fn quoted(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).collect()
}

#[test]
fn the_docs_name_only_code_that_exists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    // The settings app's too (settings/CLAUDE.md, ARCHITECTURE.md's section).
    for dir in [
        "src",
        "tests",
        "fuzz/fuzz_targets",
        "settings/app/src",
        "settings/model/src",
        "settings/model/tests",
    ] {
        files_under(&root.join(dir), &mut sources);
    }
    sources.push(root.join("build.rs"));

    // Every identifier of the code (each file's, and all of them), the file
    // names, Pila's modules and the types it declares.
    let mut names = HashSet::new();
    let mut types = HashSet::new();
    let texts: Vec<(PathBuf, String)> = sources
        .iter()
        .map(|p| (p.clone(), std::fs::read_to_string(p).unwrap()))
        .collect();
    let mut file_code: Vec<(&Path, HashSet<String>)> = Vec::new();
    for (path, text) in &texts {
        let code = code_only(text);
        let words: Vec<&str> = identifiers(&code).collect();
        for pair in words.windows(2) {
            if ["struct", "enum", "trait", "type"].contains(&pair[0]) {
                types.insert(pair[1].to_string());
            }
        }
        let words: HashSet<String> = words.into_iter().map(str::to_string).collect();
        names.extend(words.iter().cloned());
        file_code.push((path.strip_prefix(root).unwrap(), words));
    }
    // Whether `item` is in the code of a file `of` picks.
    let in_code = |item: &str, of: &dyn Fn(&Path) -> bool| {
        file_code
            .iter()
            .any(|(path, words)| of(path) && words.contains(item))
    };
    let file_names: HashSet<String> = sources
        .iter()
        .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
        .collect();
    let mut modules: HashSet<String> = sources
        .iter()
        .filter(|p| {
            p.starts_with(root.join("src"))
                || p.starts_with(root.join("settings/app/src"))
                || p.starts_with(root.join("settings/model/src"))
        })
        .filter_map(|p| p.file_stem()?.to_str().map(str::to_string))
        .filter(|m| m != "mod" && m != "lib" && m != "main")
        .collect();
    modules.extend(["udev", "handlers", "grabs"].map(String::from));

    // The docs, and the comments of the code.
    let mut docs: Vec<(String, String)> = [
        "docs/ARCHITECTURE.md",
        "docs/MULTI_GPU.md",
        "CLAUDE.md",
        "tests/CLAUDE.md",
        "scripts/CLAUDE.md",
        "settings/CLAUDE.md",
        "CONTRIBUTING.md",
    ]
    .iter()
    .map(|p| {
        (
            p.to_string(),
            std::fs::read_to_string(root.join(p)).unwrap(),
        )
    })
    .collect();
    for (path, text) in &texts {
        if !path.starts_with(root.join("src")) {
            continue;
        }
        let comments: Vec<&str> = text
            .lines()
            .filter_map(|line| line.find("//").map(|at| &line[at..]))
            .collect();
        let rel = path.strip_prefix(root).unwrap().display().to_string();
        docs.push((rel, comments.join("\n")));
    }

    let mut stale = Vec::new();
    for (doc, text) in &docs {
        for token in quoted(text) {
            let token = token.trim().trim_end_matches("()");
            if token.contains(char::is_whitespace) || token.contains('*') || token.is_empty() {
                continue;
            }
            let (path, item) = match token.split_once("::") {
                Some((path, item)) => (path, Some(item)),
                None => (token, None),
            };
            let item = item.map(|i| i.rsplit("::").next().unwrap_or(i));
            if let Some(file) = path.strip_suffix(".rs") {
                let name = format!("{}.rs", file.rsplit('/').next().unwrap_or(file));
                let this_file = |p: &Path| p.ends_with(path);
                if !file_names.contains(&name) {
                    stale.push(format!("{doc}: `{token}` (no such file)"));
                } else if let Some(item) = item.filter(|i| !in_code(i, &this_file)) {
                    stale.push(format!("{doc}: `{token}` (no {item} in {path})"));
                }
                continue;
            }
            let Some(item) = item else {
                continue;
            };
            let first = path.split("::").next().unwrap_or(path);
            if identifiers(item).count() != 1 {
                continue;
            }
            // A module's file (`first.rs`, `first/mod.rs`) or a file in its
            // directory.
            let in_module = |p: &Path| {
                p.file_stem().is_some_and(|stem| stem == first)
                    || p.parent().is_some_and(|dir| dir.iter().any(|c| c == first))
            };
            if modules.contains(first) && !types.contains(first) {
                if !in_code(item, &in_module) {
                    stale.push(format!("{doc}: `{token}` (no {item} in {first})"));
                }
            } else if (types.contains(first) || first == "crate") && !names.contains(item) {
                stale.push(format!("{doc}: `{token}` (no {item})"));
            }
        }
    }
    assert!(
        stale.is_empty(),
        "names in the docs that aren't in the code:\n{}",
        stale.join("\n")
    );
}

/// Antigravity reads `AGENTS.md` with its `@[label](path)` includes expanded
/// and truncates a rule file past 24,000 bytes, so `CLAUDE.md`, inlined there,
/// would lose its end without a word.
#[test]
fn agents_md_with_claude_md_inlined_fits_antigravity_rule_limit() {
    const LIMIT: usize = 24_000;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let agents = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    let include = "@[CLAUDE.md](CLAUDE.md)";
    assert!(
        agents.contains(include),
        "AGENTS.md no longer inlines CLAUDE.md"
    );
    let claude = std::fs::read_to_string(root.join("CLAUDE.md")).unwrap();
    let expanded = agents.replace(include, &claude).len();
    assert!(
        expanded <= LIMIT,
        "AGENTS.md with CLAUDE.md inlined is {expanded} bytes, over Antigravity's \
         {LIMIT}-byte limit for a rule file: shorten CLAUDE.md, or move a section \
         into a file AGENTS.md only points to"
    );
}
