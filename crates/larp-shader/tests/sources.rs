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
/// `larp_shader::sources()` so test edits never invalidate cached shaders:
/// `(module_path_under_src, declaring_parent_file, module_ident)`.
const TEST_ONLY_MODULES: &[(&str, &str, &str)] =
    &[("emit/buffer_tests.rs", "emit/mod.rs", "buffer_tests")];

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
        } else if TEST_ONLY_MODULES.iter().any(|(file, _, _)| *file == name) {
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

    // Ensure every module listed in `TEST_ONLY_MODULES` remains gated by
    // `#[cfg(test)]` (ignoring blank lines and `///` outer doc comments).
    for &(module_file, parent_file, mod_ident) in TEST_ONLY_MODULES {
        let parent_src = std::fs::read_to_string(src.join(parent_file)).unwrap();
        let parent_lines: Vec<&str> = parent_src.lines().collect();
        let exact_decl = format!("mod {mod_ident};");
        let pub_decl = format!(" mod {mod_ident};");
        let decls: Vec<usize> = parent_lines
            .iter()
            .enumerate()
            .filter_map(|(idx, line)| {
                let trimmed = line.trim();
                (trimmed == exact_decl || trimmed.ends_with(&pub_decl)).then_some(idx)
            })
            .collect();
        assert_eq!(
            decls.len(),
            1,
            "expected exactly one `mod {mod_ident};` declaration for {module_file} in `{parent_file}`, found {decls:?}"
        );
        let preceding = parent_lines[..decls[0]]
            .iter()
            .rev()
            .map(|line| line.trim())
            .find(|t| !t.is_empty() && !(t.starts_with("///") && !t.starts_with("////")));
        assert_eq!(
            preceding,
            Some("#[cfg(test)]"),
            "`mod {mod_ident};` ({module_file}) in `{parent_file}` must be preceded by `#[cfg(test)]`"
        );
    }
}
