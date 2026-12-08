//! Comment-preserving parser and atomic writer for `Larp\options.ini`.
//!
//! `bin\launch.ps1` only accepts `frame_rate` values of `30`, `40`, or `60`
//! (rejecting `frame_rate = default`), so resetting `frame_rate` to `None`
//! comments out any active `frame_rate` line while preserving its comments.
//! For `stream_budget`, `None` writes `stream_budget = default`.

use std::path::Path;

use anyhow::{Context, Result};

use crate::paths::decode_text;

const DEFAULT_OPTIONS_INI: &str = "\
; LarpCity launcher options (read by bin\\launch.ps1 and LarpLauncher.exe)
;
; frame_rate: 30, 40, or 60 (leave commented out for the title's default)
# frame_rate = 60
;
; stream_budget: streamed texture & geometry memory cap in MiB, or default
; Recommended: default (16 GB+ VRAM), 3000 (12 GB), 2500 (8-10 GB), 1500 (6 GB)
stream_budget = default
";

/// Parsed `options.ini` document with line-level comment preservation.
#[derive(Clone, Debug)]
pub struct OptionsIni {
    pub frame_rate: Option<u32>,
    pub stream_budget: Option<u32>,
    pub source_exists: bool,
    lines: Vec<String>,
}

fn parse_active_entry(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with([';', '#', '[']) {
        return None;
    }
    let (key, rest) = trimmed.split_once('=')?;
    let val = rest.split([';', '#']).next().unwrap_or("").trim();
    Some((key.trim(), val))
}

fn inline_comment(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once('=')?;
    let idx = rest.find([';', '#'])?;
    Some(rest[idx..].trim_end())
}

/// Checks whether a commented line looks like `# key = ...` or `; key = ...`.
fn is_commented_key_line(line: &str, target_key: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.starts_with([';', '#']) {
        return false;
    }
    let uncommented = trimmed.trim_start_matches([';', '#', ' ', '\t']);
    let Some((key, _)) = uncommented.split_once('=') else {
        return false;
    };
    key.trim().eq_ignore_ascii_case(target_key)
}

fn format_line_preserving_comment(original: &str, key: &str, value: &str) -> String {
    match inline_comment(original) {
        Some(comment) => format!("{key} = {value} {comment}"),
        None => format!("{key} = {value}"),
    }
}

impl OptionsIni {
    /// Loads `options.ini` from `path`, or constructs a default document when
    /// the file does not exist yet.
    pub fn load_or_default(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => {
                let text = decode_text(&bytes);
                let mut doc = Self::parse(&text);
                doc.source_exists = true;
                doc
            }
            Err(_) => {
                let mut doc = Self::parse(DEFAULT_OPTIONS_INI);
                doc.source_exists = false;
                doc
            }
        }
    }

    /// Parses `options.ini` text while retaining every line and comment.
    pub fn parse(text: &str) -> Self {
        let lines: Vec<String> = text
            .trim_start_matches('\u{FEFF}')
            .lines()
            .map(str::to_owned)
            .collect();

        let mut frame_rate = None;
        let mut stream_budget = None;

        for line in &lines {
            let Some((key, val)) = parse_active_entry(line) else {
                continue;
            };
            if key.eq_ignore_ascii_case("frame_rate") {
                if val.is_empty() || val.eq_ignore_ascii_case("default") {
                    frame_rate = None;
                } else if let Ok(v) = val.parse::<u32>()
                    && v > 0
                {
                    frame_rate = Some(v);
                }
            } else if key.eq_ignore_ascii_case("stream_budget") {
                if val.is_empty() || val.eq_ignore_ascii_case("default") {
                    stream_budget = None;
                } else if let Ok(v) = val.parse::<u32>()
                    && v > 0
                {
                    stream_budget = Some(v);
                }
            }
        }

        Self {
            frame_rate,
            stream_budget,
            source_exists: true,
            lines,
        }
    }

    /// Updates `frame_rate` and `stream_budget` in place while preserving all
    /// block comments and inline comments.
    pub fn apply_changes(&mut self, frame_rate: Option<u32>, stream_budget: Option<u32>) {
        self.frame_rate = frame_rate;
        self.stream_budget = stream_budget;

        // 1. Update `frame_rate`
        match frame_rate {
            Some(fps) => {
                let fps_str = fps.to_string();
                let active_indices: Vec<usize> = self
                    .lines
                    .iter()
                    .enumerate()
                    .filter_map(|(i, l)| {
                        parse_active_entry(l)
                            .is_some_and(|(k, _)| k.eq_ignore_ascii_case("frame_rate"))
                            .then_some(i)
                    })
                    .collect();

                if let Some(&last_idx) = active_indices.last() {
                    // Comment out any earlier duplicate active lines so the file stays clean.
                    for &dup_idx in &active_indices[..active_indices.len() - 1] {
                        self.lines[dup_idx] = format!("# {}", self.lines[dup_idx].trim_start());
                    }
                    self.lines[last_idx] =
                        format_line_preserving_comment(&self.lines[last_idx], "frame_rate", &fps_str);
                } else if let Some(idx) = self
                    .lines
                    .iter()
                    .rposition(|l| is_commented_key_line(l, "frame_rate"))
                {
                    // Preserve any inline comment that followed the commented-out value.
                    let uncommented = self.lines[idx].trim().trim_start_matches([';', '#', ' ', '\t']);
                    self.lines[idx] =
                        format_line_preserving_comment(uncommented, "frame_rate", &fps_str);
                } else {
                    self.lines.push(format!("frame_rate = {fps_str}"));
                }
            }
            None => {
                // `launch.ps1` only accepts 30/40/60, so comment out active `frame_rate` lines.
                for line in &mut self.lines {
                    if parse_active_entry(line)
                        .is_some_and(|(k, _)| k.eq_ignore_ascii_case("frame_rate"))
                    {
                        *line = format!("# {}", line.trim_start());
                    }
                }
            }
        }

        // 2. Update `stream_budget`
        let budget_str = match stream_budget {
            Some(mb) => mb.to_string(),
            None => "default".to_owned(),
        };
        let active_budget: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                parse_active_entry(l)
                    .is_some_and(|(k, _)| k.eq_ignore_ascii_case("stream_budget"))
                    .then_some(i)
            })
            .collect();

        if let Some(&last_idx) = active_budget.last() {
            for &dup_idx in &active_budget[..active_budget.len() - 1] {
                self.lines[dup_idx] = format!("# {}", self.lines[dup_idx].trim_start());
            }
            self.lines[last_idx] =
                format_line_preserving_comment(&self.lines[last_idx], "stream_budget", &budget_str);
        } else if let Some(idx) = self
            .lines
            .iter()
            .rposition(|l| is_commented_key_line(l, "stream_budget"))
        {
            let uncommented = self.lines[idx].trim().trim_start_matches([';', '#', ' ', '\t']);
            self.lines[idx] =
                format_line_preserving_comment(uncommented, "stream_budget", &budget_str);
        } else {
            self.lines.push(format!("stream_budget = {budget_str}"));
        }
    }

    /// Resets `frame_rate` (commented out) and `stream_budget` (`default`) to
    /// safe defaults.
    pub fn reset_to_safe_defaults(&mut self) {
        self.apply_changes(None, None);
    }

    /// Renders the complete `options.ini` text with a trailing newline.
    pub fn render(&self) -> String {
        let mut out = self.lines.join("\n");
        out.push('\n');
        out
    }

    /// Atomically saves the rendered `options.ini` via `.ini.new` + rename.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }
        let tmp = path.with_extension("ini.new");
        std::fs::write(&tmp, self.render().as_bytes())
            .with_context(|| format!("failed to write {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| {
            let _ = std::fs::remove_file(&tmp);
            format!(
                "failed to replace {} from {}",
                path.display(),
                tmp.display()
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_preserves_comments_and_comments_out_frame_rate_none() {
        let input = "\u{FEFF}; Header comment\n\
                     frame_rate = 60 ; cap for smoothness\n\
                     ; Budget note\n\
                     stream_budget = 2500 # 8GB VRAM\n";

        let mut doc = OptionsIni::parse(input);
        assert_eq!(doc.frame_rate, Some(60));
        assert_eq!(doc.stream_budget, Some(2500));

        // Change values while preserving inline comments
        doc.apply_changes(Some(40), Some(3000));
        assert_eq!(
            doc.render(),
            "; Header comment\n\
             frame_rate = 40 ; cap for smoothness\n\
             ; Budget note\n\
             stream_budget = 3000 # 8GB VRAM\n"
        );

        // Reset to safe defaults: frame_rate is commented out, stream_budget becomes default
        doc.reset_to_safe_defaults();
        assert_eq!(doc.frame_rate, None);
        assert_eq!(doc.stream_budget, None);
        assert_eq!(
            doc.render(),
            "; Header comment\n\
             # frame_rate = 40 ; cap for smoothness\n\
             ; Budget note\n\
             stream_budget = default # 8GB VRAM\n"
        );

        // Re-enabling frame_rate uncomments the line in place and preserves its inline comment
        doc.apply_changes(Some(30), None);
        assert_eq!(
            doc.render(),
            "; Header comment\n\
             frame_rate = 30 ; cap for smoothness\n\
             ; Budget note\n\
             stream_budget = default # 8GB VRAM\n"
        );
    }

    #[test]
    fn load_default_and_atomic_save_roundtrip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-launcher-opts-{nanos}"));
        let path = dir.join("options.ini");

        let mut doc = OptionsIni::load_or_default(&path);
        assert!(!doc.source_exists);
        assert_eq!(doc.frame_rate, None);
        assert_eq!(doc.stream_budget, None);

        doc.apply_changes(Some(60), Some(2000));
        doc.save(&path).unwrap();
        assert!(path.is_file());
        assert!(!path.with_extension("ini.new").exists());

        let reloaded = OptionsIni::load_or_default(&path);
        assert!(reloaded.source_exists);
        assert_eq!(reloaded.frame_rate, Some(60));
        assert_eq!(reloaded.stream_budget, Some(2000));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
