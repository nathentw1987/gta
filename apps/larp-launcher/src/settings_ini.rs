//! Dynamic parser and comment-preserving editor for per-title
//! `data/<title_id>/settings.ini` (the F10 settings file).
//!
//! All setting labels, descriptions, `Values:` lists (including integer range
//! expansion such as `0 to 30` and `default (off)` normalization),
//! `Takes effect...` notes, and `LARP_*` override hints are parsed dynamically
//! from the comments preceding each `key = value` line, with fallback metadata
//! from `larp_game::settings::SETTINGS` for comment-free files.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use larp_game::settings::{Page, SETTINGS, Setting, When};

use crate::paths::decode_text;

/// INI section a setting belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingSection {
    Picture,
    Untested,
    Layer,
    Other(String),
}

/// Control type inferred from the setting's `Values:` comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Toggle,
    Choices(Vec<String>),
    Path,
    FreeText,
}

/// Logical UI grouping for settings in the launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingCategory {
    DisplayOutput,
    UpscalingSharpening,
    FrameGenLatency,
    CameraHardware,
    UntestedShadowsRt,
    UntestedTexturesLod,
    UntestedWaterVolumetrics,
    UntestedWorldQuality,
    LayerStartup,
    Other,
}

impl SettingCategory {
    /// Human-readable section heading for the UI.
    pub fn title(self) -> &'static str {
        match self {
            Self::DisplayOutput => "Display & Output",
            Self::UpscalingSharpening => "Upscaling & Sharpening",
            Self::FrameGenLatency => "Frame Gen & Latency",
            Self::CameraHardware => "Camera & Hardware",
            Self::UntestedShadowsRt => "Shadows & Ray Tracing",
            Self::UntestedTexturesLod => "Textures & LOD",
            Self::UntestedWaterVolumetrics => "Water & Volumetrics",
            Self::UntestedWorldQuality => "World & General Quality",
            Self::LayerStartup => "Layer & Startup",
            Self::Other => "Other",
        }
    }

    /// Whether this category belongs to the `[untested]` section.
    pub fn is_untested(self) -> bool {
        matches!(
            self,
            Self::UntestedShadowsRt
                | Self::UntestedTexturesLod
                | Self::UntestedWaterVolumetrics
                | Self::UntestedWorldQuality
        )
    }
}

/// A single parsed setting from `settings.ini`.
#[derive(Clone, Debug)]
pub struct ParsedSetting {
    pub key: String,
    pub section: SettingSection,
    pub category: SettingCategory,
    pub label: String,
    pub description: String,
    pub when_note: Option<String>,
    pub env_override: Option<String>,
    pub value_kind: ValueKind,
    pub current_value: String,
    pub line_index: usize,
}

impl ParsedSetting {
    /// Returns `true` when the setting has a non-default value.
    pub fn is_modified(&self) -> bool {
        let trimmed = self.current_value.trim();
        !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("default")
    }

    /// Case-insensitive multi-term search across key, label, description,
    /// category, environment override, current value, and choices.
    pub fn matches_query(&self, query: &str) -> bool {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return true;
        }
        let key_lc = self.key.to_ascii_lowercase();
        let label_lc = self.label.to_ascii_lowercase();
        let desc_lc = self.description.to_ascii_lowercase();
        let val_lc = self.current_value.to_ascii_lowercase();
        let cat_lc = self.category.title().to_ascii_lowercase();
        let env_lc = self
            .env_override
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase();

        trimmed.split_whitespace().all(|term| {
            let t = term.to_ascii_lowercase();
            key_lc.contains(&t)
                || label_lc.contains(&t)
                || desc_lc.contains(&t)
                || val_lc.contains(&t)
                || cat_lc.contains(&t)
                || env_lc.contains(&t)
                || match &self.value_kind {
                    ValueKind::Choices(choices) => {
                        choices.iter().any(|c| c.to_ascii_lowercase().contains(&t))
                    }
                    _ => false,
                }
        })
    }
}

/// Full parsed `settings.ini` document with comment-preserving rendering.
#[derive(Clone, Debug)]
pub struct SettingsIniDoc {
    pub settings: Vec<ParsedSetting>,
    pub source_exists: bool,
    lines: Vec<String>,
}

fn entry(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with([';', '#', '[']) {
        return None;
    }
    let (key, value) = t.split_once('=')?;
    let value = value.split([';', '#']).next().unwrap_or("");
    Some((key.trim(), value.trim()))
}

fn inline_comment(line: &str) -> Option<&str> {
    let (_, value) = line.split_once('=')?;
    let at = value.find([';', '#'])?;
    Some(value[at..].trim_end())
}

fn section_name(page: Page) -> &'static str {
    match page {
        Page::Picture => "picture",
        Page::Untested => "untested",
    }
}

fn setting_values_text(setting: &Setting) -> String {
    let numbers: Vec<Option<i64>> = setting
        .choices
        .iter()
        .map(|c| c.text.parse::<i64>().ok().filter(|&n| n as f64 == c.value))
        .collect();
    let consecutive = numbers.len() > 4
        && numbers.iter().all(Option::is_some)
        && numbers
            .windows(2)
            .all(|w| w[1].unwrap() == w[0].unwrap() + 1);
    if consecutive {
        return format!(
            "default, {} to {}",
            setting.choices[0].text,
            setting.choices[setting.choices.len() - 1].text
        );
    }
    let mut out = String::from("default");
    for c in setting.choices {
        out.push_str(", ");
        out.push_str(c.text);
    }
    out
}

fn when_text(when: When) -> String {
    match when {
        When::Now => "Takes effect at once.".into(),
        When::Reset => {
            "Takes effect at once: the title makes its renderer's resources again.".into()
        }
        When::Start(why) => format!("Takes effect at the next start ({why})."),
    }
}

fn classify_section(name: &str) -> SettingSection {
    match name.trim().to_ascii_lowercase().as_str() {
        "picture" => SettingSection::Picture,
        "untested" => SettingSection::Untested,
        "layer" => SettingSection::Layer,
        other => SettingSection::Other(other.to_owned()),
    }
}

fn categorize(section: &SettingSection, key: &str) -> SettingCategory {
    let k = key.to_ascii_lowercase();
    match section {
        SettingSection::Layer => SettingCategory::LayerStartup,
        SettingSection::Other(_) => SettingCategory::Other,
        SettingSection::Picture => match k.as_str() {
            "upscaler" | "upscaler_mode" | "upscaler_sharpening" | "scaling_mode" | "taa" => {
                SettingCategory::UpscalingSharpening
            }
            "frame_generation" | "frame_generator" | "reflex" => SettingCategory::FrameGenLatency,
            "first_person" | "texture_detail" | "nvapi_cvv" => SettingCategory::CameraHardware,
            "language"
            | "resolution"
            | "frame_rate"
            | "sync_interval"
            | "gamma"
            | "exposure"
            | "hud_placement"
            | "hud_scale"
            | "motion_blur"
            | "motion_blur_limit"
            | "motion_blur_scale" => SettingCategory::DisplayOutput,
            _ if k.contains("upscal") || k.contains("sharpen") || k.contains("taa") => {
                SettingCategory::UpscalingSharpening
            }
            _ if k.contains("frame_gen") || k.contains("reflex") || k.contains("latency") => {
                SettingCategory::FrameGenLatency
            }
            _ if k.contains("camera") || k.contains("nvapi") || k.contains("texture") => {
                SettingCategory::CameraHardware
            }
            _ => SettingCategory::DisplayOutput,
        },
        SettingSection::Untested => {
            if k.starts_with("water_")
                || k.starts_with("volumetrics_")
                || k.starts_with("deepsurface_")
            {
                SettingCategory::UntestedWaterVolumetrics
            } else if k.contains("shadow")
                || k.starts_with("rt_")
                || k.contains("bvh")
                || k.contains("global_illumination")
                || k == "lighting_quality"
                || k.contains("mirror")
                || k.contains("reflection")
                || k.contains("ssro")
                || k.contains("alpha_transmission")
                || k.contains("lens_flares")
            {
                SettingCategory::UntestedShadowsRt
            } else if k.contains("texture")
                || k.contains("lod")
                || k.contains("distance")
                || k.contains("small_cull")
                || k.contains("imposter")
                || k.contains("pom_")
                || k.contains("decal")
                || k.contains("mip")
                || k == "vehicle_hd_count"
                || k == "tessellation"
            {
                SettingCategory::UntestedTexturesLod
            } else {
                SettingCategory::UntestedWorldQuality
            }
        }
    }
}

fn humanize_key(key: &str) -> String {
    let mut out = String::new();
    for (idx, part) in key.split('_').filter(|p| !p.is_empty()).enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            if idx == 0 {
                out.extend(first.to_uppercase());
            } else {
                out.push(first);
            }
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        key.to_owned()
    } else {
        out
    }
}

fn split_label_and_description(joined: &str) -> (String, String) {
    let trimmed = joined.trim();
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }
    // Handle labels that already end in a period, e.g.
    // "Texture distance, high mat.. Texture detail distance scale, high-detail materials."
    let double_dot = trimmed.find(".. ");
    let single_dot = trimmed.find(". ");
    match (double_dot, single_dot) {
        (Some(dd), Some(sd)) if dd <= sd => {
            let label = trimmed[..=dd].trim().to_owned();
            let desc = trimmed[dd + 3..].trim().to_owned();
            (label, desc)
        }
        (Some(dd), None) => {
            let label = trimmed[..=dd].trim().to_owned();
            let desc = trimmed[dd + 3..].trim().to_owned();
            (label, desc)
        }
        (_, Some(sd)) => {
            let label = trimmed[..sd].trim().to_owned();
            let desc = trimmed[sd + 2..].trim().to_owned();
            (label, desc)
        }
        (None, None) => (trimmed.trim_end_matches('.').trim().to_owned(), String::new()),
    }
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    h.windows(n.len())
        .position(|w| w.eq_ignore_ascii_case(n))
}

fn extract_env_override(meta: &str) -> (String, Option<String>) {
    // Match patterns like `LARP_RESOLUTION wins over it.` or `LARP_KEEP_GRAPHICS_PIPELINES wins.`
    let bytes = meta.as_bytes();
    let mut search_from = 0usize;
    while let Some(rel) = meta[search_from..].find("LARP_") {
        let start = search_from + rel;
        let mut end = start + "LARP_".len();
        while end < bytes.len()
            && (bytes[end].is_ascii_uppercase()
                || bytes[end].is_ascii_digit()
                || bytes[end] == b'_')
        {
            end += 1;
        }
        let var = &meta[start..end];
        let after = meta[end..].trim_start();
        if after.to_ascii_lowercase().starts_with("wins") {
            let before = meta[..start].trim_end();
            return (before.to_owned(), Some(var.to_owned()));
        }
        search_from = end;
    }
    (meta.to_owned(), None)
}

fn normalize_choice_token(token: &str) -> String {
    let t = token.trim().trim_end_matches('.').trim();
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("default (") && t.ends_with(')') {
        return "default".to_owned();
    }
    t.to_owned()
}

fn parse_values_kind(values_str: &str) -> ValueKind {
    let clean = values_str.trim().trim_end_matches('.').trim();
    if clean.is_empty() {
        return ValueKind::FreeText;
    }
    let lower = clean.to_ascii_lowercase();
    if lower.contains("folder's path")
        || lower.contains("folder path")
        || lower.contains("a path")
    {
        return ValueKind::Path;
    }

    let mut choices: Vec<String> = Vec::new();
    for raw_tok in clean.split(',') {
        let tok = normalize_choice_token(raw_tok);
        if tok.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = tok.split_once(" to ")
            && let (Ok(start), Ok(end)) = (start_s.trim().parse::<i64>(), end_s.trim().parse::<i64>())
            && start <= end
            && (end - start) <= 256
        {
            for n in start..=end {
                let s = n.to_string();
                if !choices.iter().any(|c| c.eq_ignore_ascii_case(&s)) {
                    choices.push(s);
                }
            }
            continue;
        }
        if !choices.iter().any(|c| c.eq_ignore_ascii_case(&tok)) {
            choices.push(tok);
        }
    }

    if choices.is_empty() {
        return ValueKind::FreeText;
    }

    // Ensure `default` is first if present or add it for consistency.
    if let Some(pos) = choices.iter().position(|c| c.eq_ignore_ascii_case("default")) {
        if pos != 0 {
            let def = choices.remove(pos);
            choices.insert(0, def);
        }
    } else {
        choices.insert(0, "default".to_owned());
    }

    if choices.len() == 3 {
        let a = choices[0].to_ascii_lowercase();
        let b = choices[1].to_ascii_lowercase();
        let c = choices[2].to_ascii_lowercase();
        if a == "default" && ((b == "off" && c == "on") || (b == "on" && c == "off")) {
            return ValueKind::Toggle;
        }
    }

    if choices.len() >= 2 {
        ValueKind::Choices(choices)
    } else {
        ValueKind::FreeText
    }
}

struct ParsedCommentMeta {
    label: String,
    description: String,
    when_note: Option<String>,
    env_override: Option<String>,
    value_kind: Option<ValueKind>,
}

fn parse_comment_block(comment_lines: &[String]) -> ParsedCommentMeta {
    let mut desc_lines: Vec<&str> = Vec::new();
    let mut meta_lines: Vec<&str> = Vec::new();
    let mut in_meta = false;

    for line in comment_lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if !in_meta && find_ascii_case_insensitive(t, "Values:").is_some() {
            in_meta = true;
        }
        if in_meta {
            meta_lines.push(t);
        } else {
            desc_lines.push(t);
        }
    }

    let (label, description) = split_label_and_description(&desc_lines.join(" "));

    if meta_lines.is_empty() {
        return ParsedCommentMeta {
            label,
            description,
            when_note: None,
            env_override: None,
            value_kind: None,
        };
    }

    let meta_joined = meta_lines.join(" ");
    let after_values = match find_ascii_case_insensitive(&meta_joined, "Values:") {
        Some(idx) => meta_joined[idx + "Values:".len()..].trim(),
        None => meta_joined.as_str(),
    };

    let (without_env, env_override) = extract_env_override(after_values);
    let (values_part, when_note) =
        match find_ascii_case_insensitive(&without_env, "Takes effect") {
            Some(idx) => {
                let vals = without_env[..idx].trim().trim_end_matches('.').trim();
                let when = without_env[idx..].trim();
                let when_opt = (!when.is_empty()).then(|| when.to_owned());
                (vals, when_opt)
            }
            None => (without_env.trim().trim_end_matches('.').trim(), None),
        };

    let value_kind = (!values_part.is_empty()).then(|| parse_values_kind(values_part));

    ParsedCommentMeta {
        label,
        description,
        when_note,
        env_override,
        value_kind,
    }
}

fn fallback_from_registry(key: &str) -> Option<(String, String, Option<String>, Option<String>, ValueKind)> {
    if let Some(s) = SETTINGS.iter().find(|s| s.key == key) {
        let values_str = setting_values_text(s);
        let kind = parse_values_kind(&values_str);
        return Some((
            s.label.to_owned(),
            s.about.to_owned(),
            Some(when_text(s.when)),
            s.env.map(str::to_owned),
            kind,
        ));
    }
    if key.eq_ignore_ascii_case("pipeline_cache_dir") {
        return Some((
            "Pipeline cache folder".to_owned(),
            "Where compiled pipelines and pipeline lists are kept instead of cache/pipelines."
                .to_owned(),
            Some("Takes effect at the next start.".to_owned()),
            Some("LARP_PIPELINE_CACHE_DIR".to_owned()),
            ValueKind::Path,
        ));
    }
    if key.eq_ignore_ascii_case("keep_graphics_pipelines") {
        return Some((
            "Keep warmed graphics pipelines resident in system RAM".to_owned(),
            "Enable only on PCs with 64 GB or more of installed system RAM and sufficient commit headroom.".to_owned(),
            Some("Takes effect at the next start.".to_owned()),
            Some("LARP_KEEP_GRAPHICS_PIPELINES".to_owned()),
            ValueKind::Toggle,
        ));
    }
    None
}

impl SettingsIniDoc {
    /// Generates the default `settings.ini` text matching
    /// `crates/larp-hle/src/settings/file.rs` (`larp_game::settings::SETTINGS`
    /// plus `[layer]` keys `pipeline_cache_dir` and `keep_graphics_pipelines`).
    pub fn default_ini_text() -> String {
        let mut out = String::from(
            "; The compatibility layer's settings for this title: the title's graphics settings, which the\n\
; console build has no menu for, and the layer's own options.\n\
;\n\
; `default` leaves the title's own value (the layer's, for one of the layer's options): with every key at\n\
; default this file changes nothing. The menu over the game (F10) shows the same options and writes\n\
; each change here at once, keeping these comments. An environment variable that sets the same thing\n\
; (each option's comment names it) wins over this file. Unknown keys and values not listed are\n\
; reported in the log and ignored.\n",
        );
        for page in [Page::Picture, Page::Untested] {
            out.push('\n');
            match page {
                Page::Picture => {
                    out.push_str("; Settings whose effect was read in the title's code.\n");
                }
                Page::Untested => {
                    out.push_str(
                        "; Untested: settings the title reads whose effect on this host is not known. Quality levels:\n\
                         ; low, medium, high, ultra.\n",
                    );
                }
            }
            out.push_str(&format!("[{}]\n", section_name(page)));
            for s in SETTINGS.iter().filter(|s| s.page == page) {
                out.push('\n');
                out.push_str(&format!("; {}. {}\n", s.label, s.about));
                let mut tail = format!("Values: {}. {}", setting_values_text(s), when_text(s.when));
                if let Some(var) = s.env {
                    tail.push_str(&format!(" {var} wins over it."));
                }
                out.push_str(&format!("; {tail}\n"));
                out.push_str(&format!("{} = default\n", s.key));
            }
        }
        out.push_str(
            "\n; Layer settings read at startup.\n\
             [layer]\n\
             \n\
             ; Pipeline cache folder. Where compiled pipelines (the driver's blobs) and the lists of the title's\n\
             ; pipelines are kept, in place of the `pipelines` folder of the cache. A path with `;` or `#` in it\n\
             ; cannot be written here (the variable takes any).\n\
             ; Values: default, a folder's path. Takes effect at the next start. LARP_PIPELINE_CACHE_DIR wins over it.\n\
             pipeline_cache_dir = default\n\
             \n\
             ; Keep warmed graphics pipelines resident in system RAM. Enable only on PCs with 64 GB\n\
             ; or more of installed system RAM and sufficient commit headroom.\n\
             ; Values: default (off), off, on. Takes effect at the next start. LARP_KEEP_GRAPHICS_PIPELINES wins.\n\
             keep_graphics_pipelines = default\n",
        );
        out
    }

    /// Loads `settings.ini` from `path`, or parses [`Self::default_ini_text`]
    /// when the file does not exist yet.
    pub fn load_or_default(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => {
                let text = decode_text(&bytes);
                Self::parse(&text, true)
            }
            Err(_) => {
                let text = Self::default_ini_text();
                Self::parse(&text, false)
            }
        }
    }

    /// Dynamically parses a `settings.ini` string, extracting labels,
    /// descriptions, value choices, takes-effect notes, and `LARP_*` env
    /// overrides from comments while keeping all raw lines for lossless saves.
    pub fn parse(text: &str, source_exists: bool) -> Self {
        let lines: Vec<String> = text
            .trim_start_matches('\u{FEFF}')
            .lines()
            .map(|line| {
                if let Some((old_key, _)) = entry(line)
                    && let Some(new_key) = larp_game::settings::renamed_key(old_key)
                {
                    return line.replacen(old_key, new_key, 1);
                }
                line.to_owned()
            })
            .collect();

        let mut settings: Vec<ParsedSetting> = Vec::new();
        let mut current_section = SettingSection::Other(String::new());
        let mut pending_comments: Vec<String> = Vec::new();

        for (line_index, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                pending_comments.clear();
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                let inner = &trimmed[1..trimmed.len() - 1];
                current_section = classify_section(inner);
                pending_comments.clear();
                continue;
            }
            if trimmed.starts_with([';', '#']) {
                let comment_body = trimmed.trim_start_matches([';', '#']).trim();
                pending_comments.push(comment_body.to_owned());
                continue;
            }
            if let Some((key, value)) = entry(line) {
                let comment_meta = parse_comment_block(&pending_comments);
                pending_comments.clear();

                let fallback = fallback_from_registry(key);
                let label = if !comment_meta.label.is_empty() {
                    comment_meta.label
                } else if let Some((ref fl, _, _, _, _)) = fallback {
                    fl.clone()
                } else {
                    humanize_key(key)
                };
                let description = if !comment_meta.description.is_empty() {
                    comment_meta.description
                } else if let Some((_, ref fd, _, _, _)) = fallback {
                    fd.clone()
                } else {
                    String::new()
                };
                let when_note = comment_meta
                    .when_note
                    .or_else(|| fallback.as_ref().and_then(|f| f.2.clone()));
                let env_override = comment_meta
                    .env_override
                    .or_else(|| fallback.as_ref().and_then(|f| f.3.clone()));
                let value_kind = comment_meta
                    .value_kind
                    .or_else(|| fallback.as_ref().map(|f| f.4.clone()))
                    .unwrap_or(ValueKind::FreeText);

                let category = categorize(&current_section, key);
                let parsed = ParsedSetting {
                    key: key.to_owned(),
                    section: current_section.clone(),
                    category,
                    label,
                    description,
                    when_note,
                    env_override,
                    value_kind,
                    current_value: value.to_owned(),
                    line_index,
                };

                // Last line wins for duplicate keys, matching `larp-hle`.
                if let Some(existing) = settings
                    .iter_mut()
                    .find(|s| s.key.eq_ignore_ascii_case(key))
                {
                    *existing = parsed;
                } else {
                    settings.push(parsed);
                }
            }
        }

        Self {
            settings,
            source_exists,
            lines,
        }
    }

    /// Updates `key` to `value` while preserving its line's inline comment and
    /// all surrounding block comments. Returns `true` if updated or inserted.
    pub fn set_value(&mut self, key: &str, value: &str) -> bool {
        let canonical = larp_game::settings::renamed_key(key).unwrap_or(key);
        let trimmed_val = value.trim();
        let val_to_write = if trimmed_val.is_empty() {
            "default"
        } else {
            trimmed_val
        };

        if let Some(setting) = self
            .settings
            .iter_mut()
            .find(|s| s.key.eq_ignore_ascii_case(canonical))
        {
            setting.current_value = val_to_write.to_owned();
            let idx = setting.line_index;
            if idx < self.lines.len() {
                let new_line = match inline_comment(&self.lines[idx]) {
                    Some(comment) => format!("{} = {} {}", setting.key, val_to_write, comment),
                    None => format!("{} = {}", setting.key, val_to_write),
                };
                self.lines[idx] = new_line;
            }
            return true;
        }

        // Allow inserting well-known `[layer]` or `SETTINGS` keys missing from older files.
        let section = if canonical.eq_ignore_ascii_case("pipeline_cache_dir")
            || canonical.eq_ignore_ascii_case("keep_graphics_pipelines")
        {
            Some(("layer", SettingSection::Layer))
        } else {
            SETTINGS.iter().find(|s| s.key == canonical).map(|s| match s.page {
                Page::Picture => ("picture", SettingSection::Picture),
                Page::Untested => ("untested", SettingSection::Untested),
            })
        };

        let Some((sec_str, sec_enum)) = section else {
            return false;
        };

        let header = format!("[{sec_str}]");
        let new_line = format!("{canonical} = {val_to_write}");
        let insert_idx = if let Some(start) = self
            .lines
            .iter()
            .position(|l| l.trim().eq_ignore_ascii_case(&header))
        {
            let end = self.lines[start + 1..]
                .iter()
                .position(|l| l.trim().starts_with('['))
                .map_or(self.lines.len(), |n| start + 1 + n);
            let after = (start + 1..end)
                .rev()
                .find(|&i| entry(&self.lines[i]).is_some())
                .unwrap_or(start);
            let pos = after + 1;
            self.lines.insert(pos, new_line);
            for s in &mut self.settings {
                if s.line_index >= pos {
                    s.line_index += 1;
                }
            }
            pos
        } else {
            if !self.lines.is_empty() && !self.lines.last().is_some_and(|l| l.trim().is_empty()) {
                self.lines.push(String::new());
            }
            self.lines.push(header);
            let pos = self.lines.len();
            self.lines.push(new_line);
            pos
        };

        let fallback = fallback_from_registry(canonical);
        let (label, description, when_note, env_override, value_kind) = match fallback {
            Some(f) => f,
            None => (
                humanize_key(canonical),
                String::new(),
                None,
                None,
                ValueKind::FreeText,
            ),
        };
        let category = categorize(&sec_enum, canonical);
        self.settings.push(ParsedSetting {
            key: canonical.to_owned(),
            section: sec_enum,
            category,
            label,
            description,
            when_note,
            env_override,
            value_kind,
            current_value: val_to_write.to_owned(),
            line_index: insert_idx,
        });
        true
    }

    /// Resets every parsed setting back to `default` while keeping all
    /// comments and inline comments intact.
    pub fn reset_to_safe_defaults(&mut self) {
        let keys: Vec<String> = self.settings.iter().map(|s| s.key.clone()).collect();
        for key in keys {
            self.set_value(&key, "default");
        }
    }

    /// Number of settings currently set to a non-default value.
    pub fn modified_count(&self) -> usize {
        self.settings.iter().filter(|s| s.is_modified()).count()
    }

    /// Returns the custom `pipeline_cache_dir` path if configured in `[layer]`.
    pub fn pipeline_cache_dir(&self) -> Option<PathBuf> {
        let setting = self
            .settings
            .iter()
            .find(|s| s.key.eq_ignore_ascii_case("pipeline_cache_dir"))?;
        if !setting.is_modified() {
            return None;
        }
        let cleaned = setting
            .current_value
            .trim()
            .trim_matches('"')
            .trim_matches('\'');
        if cleaned.is_empty() {
            None
        } else {
            Some(PathBuf::from(cleaned))
        }
    }

    /// Renders the complete `settings.ini` text with a trailing newline.
    pub fn render(&self) -> String {
        let mut text = self.lines.join("\n");
        text.push('\n');
        text
    }

    /// Atomically writes `settings.ini` via `.ini.new` + rename.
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
    fn parses_every_default_f10_setting_and_layer_keys_dynamically() {
        let text = SettingsIniDoc::default_ini_text();
        let doc = SettingsIniDoc::parse(&text, false);

        // Every setting in `larp_game::settings::SETTINGS` plus the 2 `[layer]` keys.
        assert_eq!(doc.settings.len(), SETTINGS.len() + 2);
        assert_eq!(doc.modified_count(), 0);
        assert_eq!(doc.pipeline_cache_dir(), None);

        for def in SETTINGS {
            let parsed = doc
                .settings
                .iter()
                .find(|s| s.key == def.key)
                .unwrap_or_else(|| panic!("missing setting {}", def.key));
            assert_eq!(parsed.label, def.label, "label mismatch for {}", def.key);
            assert_eq!(
                parsed.description, def.about,
                "description mismatch for {}",
                def.key
            );
            assert_eq!(
                parsed.env_override.as_deref(),
                def.env,
                "env mismatch for {}",
                def.key
            );
            assert!(
                parsed.when_note.is_some(),
                "missing when_note for {}",
                def.key
            );
            assert!(!parsed.is_modified());
        }

        // Verify integer range expansion for `gamma` (0 to 30 -> default + 31 integers = 32 choices)
        let gamma = doc.settings.iter().find(|s| s.key == "gamma").unwrap();
        match &gamma.value_kind {
            ValueKind::Choices(choices) => {
                assert_eq!(choices.len(), 32);
                assert_eq!(choices[0], "default");
                assert_eq!(choices[1], "0");
                assert_eq!(choices[31], "30");
            }
            other => panic!("expected Choices for gamma, got {other:?}"),
        }

        // Verify toggle detection (`default, off, on` and `default (off), off, on`)
        let motion_blur = doc.settings.iter().find(|s| s.key == "motion_blur").unwrap();
        assert_eq!(motion_blur.value_kind, ValueKind::Toggle);

        let keep_pipes = doc
            .settings
            .iter()
            .find(|s| s.key == "keep_graphics_pipelines")
            .unwrap();
        assert_eq!(keep_pipes.section, SettingSection::Layer);
        assert_eq!(keep_pipes.category, SettingCategory::LayerStartup);
        assert_eq!(keep_pipes.value_kind, ValueKind::Toggle);
        assert_eq!(
            keep_pipes.env_override.as_deref(),
            Some("LARP_KEEP_GRAPHICS_PIPELINES")
        );

        // Verify path detection
        let cache_dir = doc
            .settings
            .iter()
            .find(|s| s.key == "pipeline_cache_dir")
            .unwrap();
        assert_eq!(cache_dir.value_kind, ValueKind::Path);
        assert_eq!(
            cache_dir.env_override.as_deref(),
            Some("LARP_PIPELINE_CACHE_DIR")
        );
    }

    #[test]
    fn preserves_all_comments_and_inline_comments_on_edit_and_reset() {
        let input = "\u{FEFF}; Top comment\n\
                     [picture]\n\
                     \n\
                     ; Upscaler. Pick an upscaler.\n\
                     ; Values: default, off, dlss, fsr, dittosr. Takes effect at once. LARP_UPSCALER wins over it.\n\
                     upscaler = fsr ; my custom note\n\
                     \n\
                     ; Motion blur. Blur toggle.\n\
                     ; Values: default, off, on. Takes effect at once.\n\
                     motion_blur = off # crisp image\n\
                     \n\
                     [layer]\n\
                     ; Pipeline cache folder. Custom path.\n\
                     ; Values: default, a folder's path. Takes effect at the next start. LARP_PIPELINE_CACHE_DIR wins over it.\n\
                     pipeline_cache_dir = D:\\LarpCache ; fast nvme\n";

        let mut doc = SettingsIniDoc::parse(input, true);
        assert_eq!(doc.modified_count(), 3);
        assert_eq!(doc.pipeline_cache_dir(), Some(PathBuf::from("D:\\LarpCache")));

        assert!(doc.set_value("upscaler", "dlss"));
        assert!(doc.set_value("motion_blur", "on"));
        let rendered = doc.render();
        assert!(rendered.contains("; Top comment\n"));
        assert!(rendered.contains("upscaler = dlss ; my custom note\n"));
        assert!(rendered.contains("motion_blur = on # crisp image\n"));
        assert!(rendered.contains("pipeline_cache_dir = D:\\LarpCache ; fast nvme\n"));

        doc.reset_to_safe_defaults();
        assert_eq!(doc.modified_count(), 0);
        assert_eq!(doc.pipeline_cache_dir(), None);
        let reset_rendered = doc.render();
        assert!(reset_rendered.contains("upscaler = default ; my custom note\n"));
        assert!(reset_rendered.contains("motion_blur = default # crisp image\n"));
        assert!(reset_rendered.contains("pipeline_cache_dir = default ; fast nvme\n"));
    }

    #[test]
    fn search_query_and_atomic_save_work() {
        let mut doc = SettingsIniDoc::parse(&SettingsIniDoc::default_ini_text(), false);
        let dlss_matches: Vec<&str> = doc
            .settings
            .iter()
            .filter(|s| s.matches_query("dlss"))
            .map(|s| s.key.as_str())
            .collect();
        assert!(dlss_matches.contains(&"upscaler"));
        assert!(dlss_matches.contains(&"frame_generator"));

        assert!(doc.set_value("resolution", "2560x1440"));
        assert_eq!(doc.modified_count(), 1);

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-launcher-settings-{nanos}"));
        let path = dir.join("data").join("7952987A").join("settings.ini");
        doc.save(&path).unwrap();

        let reloaded = SettingsIniDoc::load_or_default(&path);
        assert!(reloaded.source_exists);
        let res = reloaded
            .settings
            .iter()
            .find(|s| s.key == "resolution")
            .unwrap();
        assert_eq!(res.current_value, "2560x1440");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
