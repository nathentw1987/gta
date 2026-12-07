//! `larp_shader::sources` (part of what identifies the translator, and so
//! of every kept translation's key) holds every source of the crate but
//! test-only `#[cfg(test)]` modules and the data entries of the rules by hash,
//! each exactly once.
//!
//! Here, not in `src/`: `lib.rs` is among the sources, and a test added to
//! it would change the key of every kept translation.

use std::path::{Path, PathBuf};

/// What a file of data entries begins with (`emit/by_hash/`, and
/// `emit/sites/table.rs`): each program's key takes its own entries, not
/// the translator's.
const DATA_ENTRIES: &str = "// The entries of ";

/// Test-only `#[cfg(test)]` modules under `src/` excluded from
/// `larp_shader::sources()` so test edits never invalidate cached shaders.
const TEST_ONLY_MODULES: &[&str] = &["emit/buffer_tests.rs"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn sources_holds_every_source_but_the_data_entries_once() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files.sort();
    let sources = larp_shader::sources();
    let mut code = 0;
    let mut missing = Vec::new();
    let mut seen_test_only = 0;
    for path in &files {
        let text = std::fs::read_to_string(path).unwrap();
        let name = path
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let listed = sources.iter().any(|s| *s == text);
        if text.starts_with(DATA_ENTRIES) {
            assert!(
                name.starts_with("emit/by_hash/") || name == "emit/sites/table.rs",
                "{name}: data entries outside `emit/by_hash/` and `emit/sites/table.rs`"
            );
            assert!(
                !listed,
                "{name}: data entries are not the translator's sources"
            );
        } else if TEST_ONLY_MODULES.contains(&name.as_str()) {
            seen_test_only += 1;
            assert!(
                !listed,
                "{name}: test-only `#[cfg(test)]` modules are not the translator's sources"
            );
        } else {
            code += 1;
            if !listed {
                missing.push(name);
            }
        }
    }
    assert_eq!(
        seen_test_only,
        TEST_ONLY_MODULES.len(),
        "every `TEST_ONLY_MODULES` entry must exist under `src/`"
    );
    assert!(
        missing.is_empty(),
        "sources not in `larp_shader::sources`: {missing:?}"
    );
    assert_eq!(
        code,
        sources.len(),
        "`larp_shader::sources` holds an entry twice"
    );

    // Ensure `mod buffer_tests;` in `emit/mod.rs` remains gated by `#[cfg(test)]`
    // (ignoring blank lines and `///` outer doc comments).
    let emit_mod = std::fs::read_to_string(src.join("emit/mod.rs")).unwrap();
    let emit_lines: Vec<&str> = emit_mod.lines().collect();
    let decls: Vec<usize> = emit_lines
        .iter()
        .enumerate()
        .filter_map(|(idx, line)| {
            let trimmed = line.trim();
            (trimmed == "mod buffer_tests;" || trimmed.ends_with(" mod buffer_tests;"))
                .then_some(idx)
        })
        .collect();
    assert_eq!(
        decls.len(),
        1,
        "expected exactly one `mod buffer_tests;` declaration in `emit/mod.rs`, found {decls:?}"
    );
    let preceding = emit_lines[..decls[0]]
        .iter()
        .rev()
        .map(|line| line.trim())
        .find(|t| !t.is_empty() && !(t.starts_with("///") && !t.starts_with("////")));
    assert_eq!(
        preceding,
        Some("#[cfg(test)]"),
        "`mod buffer_tests;` in `emit/mod.rs` must be preceded by `#[cfg(test)]`"
    );
}
