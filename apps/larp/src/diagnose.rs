//! `larp diagnose`: one short report from a `zip-logs` archive, a log file or
//! a folder of logs, and a short fingerprint that groups identical crashes.
//!
//! The report is Markdown for a GitHub comment by default, stable JSON with
//! `--json`, and only the fingerprint with `--fingerprint`. It reads what
//! `larp zip-logs` writes, including its uncompressed (Store) ZIP, so no
//! archive library is needed. All text passes through the same UTF-16/UTF-8
//! decoding as `zip-logs`, and `C:\Users\<name>` and `/home/<name>` paths are
//! redacted before anything is printed or hashed.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::ziplogs::{decode_text, sanitize_text};

/// Most a single log may be, so a wrong path (a game archive, say) does not
/// fill memory. Larger files are read up to this many bytes, from the start.
const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
/// Most all entries of one input may be together.
const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
/// Most entries read from one folder or archive.
const MAX_ENTRIES: usize = 500;
/// Most notable lines and stack frames kept for the report.
const MAX_NOTABLE: usize = 12;
const MAX_FRAMES: usize = 3;
/// Most other signals printed in Markdown (all are in `--json`).
const MAX_OTHER_SIGNALS: usize = 5;
/// The narrowest stable-format version: a change to what is hashed should
/// change every fingerprint, so it is in the hash's own input.
const FINGERPRINT_VERSION: &str = "larp-diagnose-fingerprint-1";

pub fn run(input: &Path, json: bool, fingerprint_only: bool) -> Result<()> {
    let loaded = load_input(input)?;
    let report = analyze(&loaded);
    if fingerprint_only {
        if let Some(fingerprint) = &report.fingerprint {
            println!("{fingerprint}");
        } else {
            eprintln!("no crash fingerprint: no crash evidence in the input");
        }
    } else if json {
        print!("{}", render_json(&report));
    } else {
        print!("{}", render_markdown(&report));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reading the input

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Play,
    System,
    Crash,
    Config,
}

struct Loaded {
    /// `zip`, `directory` or `file`.
    input: &'static str,
    /// Entry names, relative to the input (never absolute paths).
    files: Vec<String>,
    play: Vec<String>,
    system: Vec<String>,
    crashes: Vec<String>,
    configs: Vec<(String, String)>,
    warnings: Vec<String>,
}

impl Loaded {
    fn new(input: &'static str) -> Self {
        Loaded {
            input,
            files: Vec::new(),
            play: Vec::new(),
            system: Vec::new(),
            crashes: Vec::new(),
            configs: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// Adds one decoded entry if its name is one diagnose knows: a larp log
    /// (`play.log`, `system.log`, `crashes.log`, or a `logs/*.log` from the
    /// zip-logs layout) or one of the three settings files. Any other file,
    /// including a different `.log`, is left out.
    fn add(&mut self, name: String, text: &str) {
        let Some(kind) = classify(&name) else {
            return;
        };
        let text = redact(&sanitize_text(text));
        match kind {
            Kind::Play => self.play.push(text),
            Kind::System => self.system.push(text),
            Kind::Crash => self.crashes.push(text),
            Kind::Config => self.configs.push((name.clone(), text)),
        }
        self.files.push(name);
    }

    fn log_texts(&self) -> impl Iterator<Item = &String> {
        self.play.iter().chain(&self.system).chain(&self.crashes)
    }

    fn log_count(&self) -> usize {
        self.play
            .iter()
            .chain(&self.system)
            .chain(&self.crashes)
            .filter(|text| !text.trim().is_empty())
            .count()
    }

    fn entry_count(&self) -> usize {
        self.files.len()
    }
}

/// The known larp log names. `logs/*.log` is the zip-logs layout: the
/// launchers name their redirected play output `larp-seriesx-kbm-<time>.log`
/// and `zip-logs` keeps it under `logs/`. A `.log` anywhere else is not a
/// crash source.
fn larp_log_kind(name: &str) -> Option<Kind> {
    let normalized = name.replace('\\', "/");
    let file = normalized.rsplit('/').next().unwrap_or(&normalized);
    let lower = file.to_ascii_lowercase();
    match lower.as_str() {
        "crashes.log" => Some(Kind::Crash),
        "play.log" => Some(Kind::Play),
        "system.log" => Some(Kind::System),
        _ if lower.ends_with(".log")
            && (normalized.starts_with("logs/") || normalized.contains("/logs/")) =>
        {
            Some(Kind::Play)
        }
        _ => None,
    }
}

fn is_settings(name: &str) -> bool {
    let normalized = name.replace('\\', "/");
    let file = normalized.rsplit('/').next().unwrap_or(&normalized);
    matches!(
        file.to_ascii_lowercase().as_str(),
        "settings.ini" | "options.ini" | "controls.ini"
    )
}

fn classify(name: &str) -> Option<Kind> {
    larp_log_kind(name).or_else(|| is_settings(name).then_some(Kind::Config))
}

fn load_input(path: &Path) -> Result<Loaded> {
    let metadata = fs::metadata(path)
        .with_context(|| format!("{}: cannot read its details", path.display()))?;
    if metadata.is_dir() {
        load_folder(path)
    } else if metadata.is_file() {
        let bytes = read_limited(path, MAX_FILE_BYTES)?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "input".to_owned());
        let mut loaded = Loaded::new("file");
        if is_zip(&bytes) || name.to_ascii_lowercase().ends_with(".zip") {
            if !is_zip(&bytes) {
                bail!("{}: named .zip but is not a ZIP archive", path.display());
            }
            load_zip(&mut loaded, &bytes)?;
        } else {
            loaded.add(name, &decode_text(&bytes));
        }
        Ok(loaded)
    } else {
        bail!("{}: not a file or folder", path.display())
    }
}

fn load_folder(root: &Path) -> Result<Loaded> {
    let mut paths = Vec::new();
    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .max_depth(12)
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        if classify(&relative).is_some() {
            paths.push((entry.into_path(), relative));
        }
    }
    paths.sort_by(|left, right| left.1.cmp(&right.1));

    let mut loaded = Loaded::new("directory");
    let mut total = 0u64;
    for (path, relative) in paths {
        if loaded.entry_count() >= MAX_ENTRIES {
            loaded.warnings.push(format!(
                "only the first {MAX_ENTRIES} log and settings files were read"
            ));
            break;
        }
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        if total.saturating_add(metadata.len()) > MAX_TOTAL_BYTES {
            loaded.warnings.push(format!(
                "{}: left out, the input is over {} MiB",
                path.display(),
                MAX_TOTAL_BYTES >> 20
            ));
            continue;
        }
        total = total.saturating_add(metadata.len());
        match read_limited(&path, MAX_FILE_BYTES) {
            Ok(bytes) => loaded.add(relative, &decode_text(&bytes)),
            Err(error) => loaded.warnings.push(format!("{error:#}")),
        }
    }
    Ok(loaded)
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let metadata = fs::metadata(path)
        .with_context(|| format!("{}: cannot read its details", path.display()))?;
    if metadata.len() > limit {
        bail!(
            "{}: {} MiB is over the {} MiB limit",
            path.display(),
            metadata.len() >> 20,
            limit >> 20
        );
    }
    fs::read(path).with_context(|| format!("reading {}", path.display()))
}

fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

fn load_zip(loaded: &mut Loaded, bytes: &[u8]) -> Result<()> {
    loaded.input = "zip";
    let (entries, mut warnings) = zip_entries(bytes)?;
    loaded.warnings.append(&mut warnings);
    let mut total = 0u64;
    for (name, data) in entries {
        if classify(&name).is_none() {
            continue;
        }
        if loaded.entry_count() >= MAX_ENTRIES {
            loaded.warnings.push(format!(
                "only the first {MAX_ENTRIES} entries of the ZIP were read"
            ));
            break;
        }
        if total.saturating_add(data.len() as u64) > MAX_TOTAL_BYTES {
            loaded.warnings.push(format!(
                "{name}: left out, the archive is over {} MiB",
                MAX_TOTAL_BYTES >> 20
            ));
            continue;
        }
        total = total.saturating_add(data.len() as u64);
        loaded.add(name, &decode_text(&data));
    }
    Ok(())
}

/// The entries of a ZIP written by `larp zip-logs`: an uncompressed (Store)
/// archive. A compressed entry (a ZIP from somewhere else) is skipped with a
/// warning rather than failing the whole report.
fn zip_entries(bytes: &[u8]) -> Result<(Vec<(String, Vec<u8>)>, Vec<String>)> {
    let end = find_eocd(bytes).context("not a ZIP (no end-of-central-directory record)")?;
    let count = u16_at(bytes, end + 10)? as usize;
    let start = u32_at(bytes, end + 16)? as usize;
    let mut at = start;
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    for index in 0..count {
        if u32_at(bytes, at)? != 0x0201_4B50 {
            bail!("ZIP central directory is damaged at entry {index} ({at:#x})");
        }
        let method = u16_at(bytes, at + 10)?;
        let size = u32_at(bytes, at + 20)? as usize;
        let name_len = u16_at(bytes, at + 28)? as usize;
        let extra_len = u16_at(bytes, at + 30)? as usize;
        let comment_len = u16_at(bytes, at + 32)? as usize;
        let local = u32_at(bytes, at + 42)? as usize;
        let name = String::from_utf8_lossy(
            bytes
                .get(at + 46..at + 46 + name_len)
                .context("ZIP entry name is cut off")?,
        )
        .into_owned();
        if method == 0 {
            if u32_at(bytes, local)? != 0x0403_4B50 {
                bail!("ZIP local header is damaged for {name}");
            }
            let local_name = u16_at(bytes, local + 26)? as usize;
            let local_extra = u16_at(bytes, local + 28)? as usize;
            let data_start = local + 30 + local_name + local_extra;
            let data = bytes
                .get(data_start..data_start + size)
                .with_context(|| format!("ZIP entry {name} is cut off"))?;
            entries.push((name, data.to_vec()));
        } else {
            warnings.push(format!(
                "{name}: compressed with ZIP method {method}; only the uncompressed Store format is read, skipped"
            ));
        }
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok((entries, warnings))
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    let start = bytes.len().saturating_sub(22 + 65_535);
    (start..bytes.len().saturating_sub(21))
        .rev()
        .find(|&at| bytes.get(at..at + 4) == Some(&0x0605_4B50u32.to_le_bytes()))
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    let bytes = bytes
        .get(at..at + 2)
        .with_context(|| format!("ZIP: short read at {at:#x}"))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    let bytes = bytes
        .get(at..at + 4)
        .with_context(|| format!("ZIP: short read at {at:#x}"))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

// ---------------------------------------------------------------------------
// Redaction

/// Replaces the user-name part of `X:\Users\<name>` and `/home/<name>` (and
/// `/Users/<name>`) with `<user>`, whatever the name is. `zip-logs` strips
/// the current `USERNAME`; this also covers archives made on another PC.
fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let lower = rest.to_ascii_lowercase();
        let hit = ["\\users\\", "/users/", "/home/"]
            .iter()
            .filter_map(|prefix| lower.find(prefix).map(|at| (at, prefix.len())))
            .min_by_key(|(at, _)| *at);
        let Some((at, prefix_len)) = hit else {
            out.push_str(rest);
            break;
        };
        let name_start = at + prefix_len;
        let name_end = rest[name_start..]
            .find(|c: char| {
                c == '\\'
                    || c == '/'
                    || c.is_whitespace()
                    || matches!(c, '"' | '\'' | ')' | ',' | ';' | '>' | '<')
            })
            .map_or(rest.len(), |end| name_start + end);
        out.push_str(&rest[..at]);
        out.push_str(&rest[at..name_start]);
        out.push_str("<user>");
        rest = &rest[name_end..];
    }
    out
}

// ---------------------------------------------------------------------------
// What the logs say

#[derive(Default)]
struct Parsed {
    build_label: Option<String>,
    build_hash: Option<String>,
    console: Option<String>,
    gpu: Option<String>,
    gpu_vendor: Option<String>,
    gpu_device: Option<String>,
    gpu_vram_mb: Option<u64>,
    driver: Option<String>,
    cpu: Option<String>,
    ram: Option<String>,
    os: Option<String>,
    launcher: Option<String>,
    profile: Option<String>,
    settings: Vec<String>,
    exit_code: Option<i64>,
    exception_code: Option<u32>,
    fault: Option<Frame>,
    frames: Vec<Frame>,
    /// Known exception/HRESULT codes seen anywhere in the log.
    codes: BTreeSet<String>,
    notable: Vec<String>,
    signals: Signals,
}

#[derive(Default)]
struct Signals {
    device_removed: bool,
    device_hung: bool,
    dred: bool,
    card_wait: bool,
    stall: bool,
    cache: bool,
    shader_replace: bool,
    dxr: bool,
    /// A line that reports a crash directly (`unhandled exception`, a panic,
    /// `crash at`), even when it has no code or module.
    crash_line: bool,
    /// DRED/heap/allocation evidence that a device removal came from shader
    /// heap or allocation pressure, not just the generic status.
    heap_capacity: bool,
}

#[derive(Clone)]
struct Frame {
    /// File name only (`larp-image-<hash>.dll`), never a path.
    module: Option<String>,
    /// `+0x...` as an RVA, or an offset inside the module.
    offset: String,
}

impl Frame {
    fn text(&self) -> String {
        match &self.module {
            Some(module) => format!("{module}+{}", self.offset),
            None => self.offset.clone(),
        }
    }

    fn stable(&self) -> String {
        let module = self
            .module
            .as_deref()
            .map(|m| m.to_ascii_lowercase())
            .unwrap_or_default();
        format!("{module}+{}", self.offset.to_ascii_lowercase())
    }
}

struct Report {
    input: &'static str,
    files: Vec<String>,
    build_label: Option<String>,
    build_hash: Option<String>,
    console: Option<String>,
    gpu: Option<String>,
    gpu_vendor: Option<String>,
    gpu_device: Option<String>,
    gpu_vram_mb: Option<u64>,
    driver: Option<String>,
    cpu: Option<String>,
    ram: Option<String>,
    os: Option<String>,
    launcher: Option<String>,
    profile: Option<String>,
    settings: Vec<String>,
    exit_code: Option<i64>,
    exception_code: Option<u32>,
    fault: Option<Frame>,
    frames: Vec<Frame>,
    signature: String,
    notable: Vec<String>,
    signals: Signals,
    /// Whether the input has any crash evidence at all. Without it there is
    /// no signature, no cause and no fingerprint.
    crash_evidence: bool,
    causes: Vec<Cause>,
    missing: Vec<String>,
    warnings: Vec<String>,
    fingerprint: Option<String>,
}

struct Cause {
    advice: &'static Advice,
    confidence: &'static str,
}

fn analyze(loaded: &Loaded) -> Report {
    let mut parsed = Parsed::default();
    for text in loaded.log_texts() {
        for raw in text.lines() {
            let line = strip_ansi(raw);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let message = message(line);
            parse_line(line, message, &mut parsed);
        }
    }
    let profile_hint = launcher_from_files(loaded, &mut parsed);
    parse_configs(loaded, &mut parsed);
    if parsed.profile.is_none() {
        parsed.profile = profile_hint;
    }
    if parsed.gpu.is_none() {
        parsed.gpu = parsed.gpu_device.clone();
    }
    if parsed.gpu_vendor.is_none() {
        if let Some(device) = parsed.gpu_device.as_deref().or(parsed.gpu.as_deref()) {
            parsed.gpu_vendor = infer_vendor(device).map(str::to_owned);
        }
    }
    parsed.frames.truncate(MAX_FRAMES);
    parsed.notable.truncate(MAX_NOTABLE);

    let signature = signature_of(&parsed);
    let crash_evidence = has_crash_evidence(&parsed);
    let fingerprint = crash_evidence.then(|| fingerprint_of(&parsed));
    let causes = causes_of(&parsed);
    let missing = missing_info(loaded, &parsed);

    Report {
        input: loaded.input,
        files: loaded.files.clone(),
        build_label: parsed.build_label,
        build_hash: parsed.build_hash,
        console: parsed.console,
        gpu: parsed.gpu,
        gpu_vendor: parsed.gpu_vendor,
        gpu_device: parsed.gpu_device,
        gpu_vram_mb: parsed.gpu_vram_mb,
        driver: parsed.driver,
        cpu: parsed.cpu,
        ram: parsed.ram,
        os: parsed.os,
        launcher: parsed.launcher,
        profile: parsed.profile,
        settings: parsed.settings,
        exit_code: parsed.exit_code,
        exception_code: parsed.exception_code,
        fault: parsed.fault,
        frames: parsed.frames,
        signature,
        notable: parsed.notable,
        signals: parsed.signals,
        crash_evidence,
        causes,
        missing,
        warnings: loaded.warnings.clone(),
        fingerprint,
    }
}

fn parse_line(full: &str, message: &str, parsed: &mut Parsed) {
    let low = message.to_ascii_lowercase();
    let whole = full.to_ascii_lowercase();

    // The host adapter, as `larp-gpu` logs it. `adapter` is an unquoted
    // description with spaces (`NVIDIA GeForce RTX 4060 Laptop GPU`), so it
    // ends at the next field, not at the first space.
    if low.contains("selected high-performance adapter") {
        if let Some(value) = adapter_value(full) {
            parsed.gpu_device = Some(value.clone());
            parsed.gpu = Some(value);
        }
        if let Some(value) = field_value(full, "vendor=") {
            parsed.gpu_vendor = Some(vendor_name(&value));
        }
        if let Some(value) = field_value(full, "vram_mb=") {
            parsed.gpu_vram_mb = value.trim().parse().ok();
        }
    }
    if low.contains("host device: skipping adapter") {
        push_notable(parsed, full);
    }
    if low.contains("d3d12 runtime") || low.contains("gpu timeout detection") {
        push_notable(parsed, full);
    }

    // The driver version is a field of the shader-replacement lines.
    if low.contains("driver") {
        if let Some(value) = field_value(full, "driver=") {
            if parsed.driver.is_none() {
                parsed.driver = Some(value);
            }
        }
    }

    // The title's settings summary, for context only. These are display
    // values; they must not count as crash evidence.
    if low.contains("options set:") {
        for key in [
            "upscaler",
            "upscaler_mode",
            "frame_generation",
            "frame_generator",
            "sync_interval",
            "desired_fps",
            "reflex",
        ] {
            if let Some(value) = key_value(full, key) {
                push_setting(parsed, key, &value);
            }
        }
    }

    // Exit code and exception.
    if let Some(code) = parse_exit(full) {
        parsed.exit_code = Some(code);
    }
    if let Some(code) = parse_exception(full) {
        parsed.exception_code = Some(code);
    }
    if low.contains("unhandled exception")
        || low.contains("first-chance exception")
        || low.contains("crash at")
        || low.contains("larp: panic")
        || low.contains("panic on thread")
    {
        parsed.signals.crash_line = true;
        if let Some(frame) = parse_frame(full) {
            parsed.fault = Some(frame);
            parsed.frames.clear();
        }
    }
    if let Some(frame) = numbered_frame(full) {
        if parsed.frames.len() < MAX_FRAMES
            && !parsed.frames.iter().any(|f| f.stable() == frame.stable())
        {
            parsed.frames.push(frame);
        }
    }
    if low.contains("larp-image-") {
        if let Some(hash) = larp_image_hash(full) {
            if parsed.build_hash.is_none() {
                parsed.build_hash = Some(hash);
            }
        }
    }

    // Codes a cause can be looked up by.
    for code in hex8_codes(full) {
        if known_code(code) {
            parsed.codes.insert(format!("0x{code:08X}"));
        }
    }

    // What happened around the crash.
    let device_removed = low.contains("device removed")
        || whole.contains("dxgi_error_device_removed")
        || whole.contains("dxgi_error_device_hung");
    if device_removed {
        parsed.signals.device_removed = true;
        push_notable(parsed, full);
    }
    if low.contains("device hung") || whole.contains("dxgi_error_device_hung") {
        parsed.signals.device_hung = true;
    }
    if low.contains("dred")
        || low.contains("breadcrumb")
        || low.contains("page fault at")
        || low.contains("faulting gpu address")
    {
        parsed.signals.dred = true;
        push_notable(parsed, full);
    }
    if heap_capacity_signal(&low) {
        parsed.signals.heap_capacity = true;
        push_notable(parsed, full);
    }
    if full.contains("CardWait") {
        parsed.signals.card_wait = true;
        push_notable(parsed, full);
    }
    if low.contains("larp_gpu::stall") || low.contains("stall:") || low.contains("no frame begun") {
        parsed.signals.stall = true;
        push_notable(parsed, full);
    }
    if shader_replace_signal(&low) {
        parsed.signals.shader_replace = true;
        push_notable(parsed, full);
    }
    if cache_signal(&low) {
        parsed.signals.cache = true;
        push_notable(parsed, full);
    }
    if dxr_signal(&low) {
        parsed.signals.dxr = true;
        push_notable(parsed, full);
    }

    // Free-form lines people paste from dxdiag and similar tools.
    for (label, field) in LABELS {
        let allow_space = matches!(*field, Field::Build | Field::Console);
        let Some(value) = value_after_label(message, label, allow_space) else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        set_field(parsed, *field, value);
    }
}

#[derive(Clone, Copy)]
enum Field {
    Build,
    Console,
    Gpu,
    Driver,
    Cpu,
    Ram,
    Os,
    Launcher,
    Profile,
}

/// Free-form labels, longest first so `gpu model` wins over `gpu`.
const LABELS: &[(&str, Field)] = &[
    ("total physical memory", Field::Ram),
    ("installed memory", Field::Ram),
    ("operating system", Field::Os),
    ("graphics card", Field::Gpu),
    ("display driver", Field::Driver),
    ("driver version", Field::Driver),
    ("video card", Field::Gpu),
    ("gpu model", Field::Gpu),
    ("windows version", Field::Os),
    ("processor", Field::Cpu),
    ("launcher", Field::Launcher),
    ("profile", Field::Profile),
    ("console", Field::Console),
    ("build", Field::Build),
    ("memory", Field::Ram),
    ("driver", Field::Driver),
    ("card name", Field::Gpu),
    ("gpu", Field::Gpu),
    ("ram", Field::Ram),
    ("cpu", Field::Cpu),
    ("os", Field::Os),
];

fn set_field(parsed: &mut Parsed, field: Field, value: &str) {
    match field {
        Field::Build => {
            let (label, hash) = parse_build(value);
            if let Some(label) = label {
                parsed.build_label = Some(label);
            }
            if let Some(hash) = hash {
                parsed.build_hash = Some(hash);
            }
        }
        Field::Console => {
            parsed.console = Some(normalize_console(value));
        }
        Field::Gpu => {
            parsed.gpu_device = Some(value.to_owned());
            parsed.gpu = Some(value.to_owned());
        }
        Field::Driver => parsed.driver = Some(value.to_owned()),
        Field::Cpu => parsed.cpu = Some(value.to_owned()),
        Field::Ram => parsed.ram = Some(value.to_owned()),
        Field::Os => parsed.os = Some(value.to_owned()),
        Field::Launcher => parsed.launcher = Some(value.to_owned()),
        Field::Profile => parsed.profile = Some(value.to_owned()),
    }
}

fn parse_build(value: &str) -> (Option<String>, Option<String>) {
    let label = value
        .split_whitespace()
        .next()
        .map(str::to_owned)
        .filter(|label| !label.is_empty());
    let hash = value
        .find('(')
        .and_then(|open| {
            value[open + 1..]
                .find(')')
                .map(|close| &value[open + 1..open + 1 + close])
        })
        .map(str::trim)
        .filter(|hash| hash.len() >= 8 && hash.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|hash| hash.to_ascii_lowercase());
    (label, hash)
}

fn normalize_console(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower.contains("series-s") || lower.contains("series s") {
        "Xbox Series S".to_owned()
    } else if lower.contains("series-x") || lower.contains("series x") {
        "Xbox Series X".to_owned()
    } else {
        value.trim().to_owned()
    }
}

fn value_after_label(line: &str, label: &str, allow_space: bool) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    if !lower.starts_with(label) {
        return None;
    }
    let rest = line[label.len()..].trim_start();
    if rest.is_empty() {
        return None;
    }
    if !(rest.starts_with(':') || rest.starts_with('=') || allow_space) {
        return None;
    }
    let value = rest
        .trim_start_matches(|c: char| c == ':' || c == '=' || c.is_whitespace())
        .trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn adapter_value(line: &str) -> Option<String> {
    let at = line.find("adapter=")?;
    let rest = &line[at + "adapter=".len()..];
    if let Some(rest) = rest.strip_prefix('"') {
        let end = rest.find('"')?;
        return (!rest[..end].is_empty()).then(|| rest[..end].to_owned());
    }
    // The description has spaces; it ends at the next field.
    let end = [" vendor=", " vram_mb=", " driver=", " error="]
        .iter()
        .filter_map(|field| rest.find(field))
        .min()
        .unwrap_or(rest.len());
    let value = rest[..end].trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn field_value(line: &str, key: &str) -> Option<String> {
    let at = line.find(key)?;
    let rest = &line[at + key.len()..];
    if let Some(rest) = rest.strip_prefix('"') {
        let end = rest.find('"')?;
        Some(rest[..end].to_owned())
    } else {
        let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        let value = rest[..end].trim_matches(|c| c == ',' || c == ';');
        (!value.is_empty()).then(|| value.to_owned())
    }
}

fn key_value(line: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=");
    let at = line.find(&needle)?;
    let rest = &line[at + needle.len()..];
    let end = rest
        .find(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .unwrap_or(rest.len());
    let value = rest[..end].trim().trim_matches('"');
    (!value.is_empty()).then(|| value.to_owned())
}

fn vendor_name(value: &str) -> String {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let hex = lower.strip_prefix("0x").unwrap_or(&lower);
    match hex {
        "10de" => "NVIDIA".to_owned(),
        "1002" => "AMD".to_owned(),
        "8086" => "Intel".to_owned(),
        _ => value.to_owned(),
    }
}

fn infer_vendor(device: &str) -> Option<&'static str> {
    let lower = device.to_ascii_lowercase();
    if ["nvidia", "geforce", "rtx", "gtx", "quadro", "tesla"]
        .iter()
        .any(|name| lower.contains(name))
    {
        Some("NVIDIA")
    } else if ["amd", "radeon", "rx ", "vega", "rdna"]
        .iter()
        .any(|name| lower.contains(name))
    {
        Some("AMD")
    } else if ["intel", "arc ", "iris", "uhd"]
        .iter()
        .any(|name| lower.contains(name))
    {
        Some("Intel")
    } else {
        None
    }
}

fn parse_exit(line: &str) -> Option<i64> {
    let lower = line.to_ascii_lowercase();
    for marker in [
        "title exited with",
        "process exited with code",
        "exited with code",
        "exit code",
        "exit status",
        "exit with",
    ] {
        if let Some(at) = lower.find(marker) {
            if let Some(code) = first_signed(&line[at + marker.len()..]) {
                return Some(code);
            }
        }
    }
    if let Some(at) = lower.find("exit") {
        let after = line[at + 4..].trim_start();
        if after.starts_with(':') || after.starts_with('=') || after.starts_with('-') {
            return first_signed(after);
        }
    }
    None
}

fn first_signed(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() && bytes[at] != b'-' && !bytes[at].is_ascii_digit() {
        at += 1;
    }
    if at >= bytes.len() {
        return None;
    }
    let start = at;
    if bytes[at] == b'-' {
        at += 1;
    }
    let digits = at;
    while at < bytes.len() && bytes[at].is_ascii_digit() {
        at += 1;
    }
    if at == digits {
        return None;
    }
    text[start..at].parse().ok()
}

fn parse_exception(line: &str) -> Option<u32> {
    let lower = line.to_ascii_lowercase();
    if [
        "unhandled exception",
        "first-chance exception",
        "exception code",
        "exception 0x",
        "exception: 0x",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        hex8_codes(line).first().copied()
    } else {
        None
    }
}

fn hex8_codes(line: &str) -> Vec<u32> {
    let bytes = line.as_bytes();
    let mut codes = Vec::new();
    let mut at = 0;
    while at + 10 <= bytes.len() {
        if bytes[at] == b'0' && matches!(bytes[at + 1], b'x' | b'X') {
            let digits = &line[at + 2..at + 10];
            if digits.bytes().all(|c| c.is_ascii_hexdigit()) {
                if let Ok(code) = u32::from_str_radix(digits, 16) {
                    codes.push(code);
                    at += 10;
                    continue;
                }
            }
        }
        at += 1;
    }
    codes
}

fn known_code(code: u32) -> bool {
    matches!(
        code,
        0x887A_0005 | 0x887A_0006 | 0xC000_0005 | 0xC000_0409 | 0x8000_0003
    )
}

fn parse_frame(line: &str) -> Option<Frame> {
    let at = line.find("+0x").or_else(|| line.find("+0X"))?;
    let module = line[..at]
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_matches(|c| matches!(c, '`' | '(' | ')' | '[' | ']' | ','));
    let digits: String = line[at + 1..]
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    if digits.is_empty() {
        return None;
    }
    let module = (!module.is_empty() && (module.contains('.') || module.contains("larp-image")))
        .then(|| module.to_owned());
    Some(Frame {
        module,
        offset: format!("0x{digits}"),
    })
}

fn numbered_frame(line: &str) -> Option<Frame> {
    let rest = line.trim_start().strip_prefix('#')?;
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    (digits > 0).then(|| parse_frame(&rest[digits..])).flatten()
}

fn larp_image_hash(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let at = lower.find("larp-image-")?;
    let hex = lower[at + "larp-image-".len()..].split('.').next()?;
    (hex.len() >= 16 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| hex.to_owned())
}

fn shader_replace_signal(low: &str) -> bool {
    low.contains("no replacement shaders")
        || low.contains("shader replacement refused")
        || low.contains("shader replacement skipped")
}

fn cache_signal(low: &str) -> bool {
    let cache = low.contains("cache");
    let pipeline = low.contains("pipeline") || low.contains("blob");
    (cache || pipeline)
        && [
            "corrupt",
            "stale",
            "incomplete",
            "cannot be opened",
            "afresh",
            " again",
            "refused",
            "failed",
            "not saved",
            "missing",
        ]
        .iter()
        .any(|marker| low.contains(marker))
}

fn dxr_signal(low: &str) -> bool {
    low.contains("needs tier 1.1")
        || (low.contains("ray-tracing tier")
            && (low.contains("tier=0.") || low.contains("tier=1.0")))
        || low.contains("no ray tracing")
        || low.contains("ray tracing: not running")
}

/// Evidence that a device removal came from shader-heap or allocation
/// pressure. The generic `0x887A0005` status alone is not this: the log must
/// say so, through a DRED conclusion ("no list was in flight and no page
/// fault" plus the shader-heap note), an explicit heap-budget diagnostic, or
/// an allocation failure.
fn heap_capacity_signal(low: &str) -> bool {
    let dred_outside = low.contains("no list was in flight and no page fault");
    let explicit_heap = low.contains("check the shader heap")
        || low.contains("shader heap filled")
        || low.contains("shader heap is full")
        || low.contains("shader heap exhausted")
        || low.contains("heap budget")
        || low.contains("001abc0f");
    let allocation = (low.contains("out of memory")
        || low.contains("out of vram")
        || low.contains("allocation failed")
        || low.contains("allocation failure")
        || low.contains("alloc_fail"))
        && (low.contains("gpu")
            || low.contains("device")
            || low.contains("heap")
            || low.contains("pipeline")
            || low.contains("shader"));
    dred_outside || explicit_heap || allocation
}

fn push_notable(parsed: &mut Parsed, line: &str) {
    let line = short(line);
    if !parsed.notable.iter().any(|seen| seen == &line) && parsed.notable.len() < MAX_NOTABLE {
        parsed.notable.push(line);
    }
}

fn short(line: &str) -> String {
    let line = line.trim();
    if line.chars().count() <= 280 {
        return line.to_owned();
    }
    let mut out: String = line.chars().take(277).collect();
    out.push_str("...");
    out
}

fn launcher_from_files(loaded: &Loaded, parsed: &mut Parsed) -> Option<String> {
    for name in &loaded.files {
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".log") {
            continue;
        }
        let console = if lower.contains("seriesx") || lower.contains("series-x") {
            Some(("Series X", "series-x"))
        } else if lower.contains("seriess") || lower.contains("series-s") {
            Some(("Series S", "series-s"))
        } else {
            None
        };
        let controls = if lower.contains("kbm") || lower.contains("keyboard") {
            Some(("keyboard & mouse", "kbm"))
        } else if lower.contains("gamepad")
            && (lower.contains("playstation") || lower.contains("-ps"))
        {
            Some(("gamepad (PlayStation)", "gamepad-ps"))
        } else if lower.contains("gamepad") && lower.contains("xbox") {
            Some(("gamepad (Xbox)", "gamepad-xbox"))
        } else {
            None
        };
        if console.is_none() && controls.is_none() {
            continue;
        }
        let mut human = Vec::new();
        let mut slug = Vec::new();
        if let Some((name, key)) = console {
            human.push(name);
            slug.push(key);
        }
        if let Some((name, key)) = controls {
            human.push(name);
            slug.push(key);
        }
        if parsed.launcher.is_none() {
            parsed.launcher = Some(human.join(", "));
        }
        return Some(slug.join("-"));
    }
    None
}

fn parse_configs(loaded: &Loaded, parsed: &mut Parsed) {
    for (_, text) in &loaded.configs {
        for raw in text.lines() {
            let line = strip_ansi(raw);
            let line = line.trim();
            if line.is_empty()
                || line.starts_with(';')
                || line.starts_with('#')
                || line.starts_with('[')
            {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.split(';').next().unwrap_or(value).trim();
            if value.is_empty() {
                continue;
            }
            match key.as_str() {
                "console" => {
                    if parsed.console.is_none() {
                        parsed.console = Some(normalize_console(value));
                    }
                }
                "profile" => parsed.profile = Some(value.to_owned()),
                "launcher" => {
                    if parsed.launcher.is_none() {
                        parsed.launcher = Some(value.to_owned());
                    }
                }
                "resolution" | "stream_budget" | "card_budget" | "frame_rate" => {
                    push_setting(parsed, &key, value);
                }
                _ => {}
            }
        }
    }
}

fn push_setting(parsed: &mut Parsed, key: &str, value: &str) {
    let line = format!("{key} {value}");
    if !parsed.settings.iter().any(|seen| seen == &line) {
        parsed.settings.push(line);
    }
}

fn strip_ansi(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == 0x1b && bytes.get(at + 1) == Some(&b'[') {
            at += 2;
            while at < bytes.len() && !(0x40..=0x7e).contains(&bytes[at]) {
                at += 1;
            }
            at = (at + 1).min(bytes.len());
        } else {
            let Some(c) = line[at..].chars().next() else {
                break;
            };
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

/// The message part of a tracing line (`2026-... INFO target: message`), so
/// labels and known texts are not looked for in the timestamp or target.
fn message(line: &str) -> &str {
    let line = line.trim_start();
    if !line.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return line;
    }
    for level in [" TRACE ", " DEBUG ", " INFO ", " WARN ", " ERROR "] {
        if let Some(at) = line.find(level) {
            let rest = line[at + level.len()..].trim_start();
            if let Some((target, message)) = rest.split_once(": ")
                && (target.contains("::") || target.starts_with("larp"))
            {
                return message;
            }
            return rest;
        }
    }
    line
}

// ---------------------------------------------------------------------------
// The fingerprint

fn fingerprint_of(parsed: &Parsed) -> String {
    let mut stable = String::new();
    stable.push_str(FINGERPRINT_VERSION);
    stable.push('\n');
    let mut field = |name: &str, value: Option<&str>| {
        stable.push_str(name);
        stable.push('=');
        stable.push_str(&normalize(value.unwrap_or("")));
        stable.push('\n');
    };
    field(
        "build",
        parsed
            .build_hash
            .as_deref()
            .or(parsed.build_label.as_deref()),
    );
    field("console", parsed.console.as_deref());
    field(
        "gpu_vendor",
        parsed
            .gpu_vendor
            .as_deref()
            .or_else(|| parsed.gpu_device.as_deref().and_then(infer_vendor)),
    );
    field(
        "gpu_device",
        parsed.gpu_device.as_deref().or(parsed.gpu.as_deref()),
    );
    field("driver", parsed.driver.as_deref());
    field("launcher", parsed.launcher.as_deref());
    field("profile", parsed.profile.as_deref());
    field(
        "exit",
        parsed.exit_code.map(|code| code.to_string()).as_deref(),
    );
    field(
        "exception",
        parsed
            .exception_code
            .map(|code| format!("0x{code:08X}"))
            .as_deref(),
    );
    field("fault", parsed.fault.as_ref().map(Frame::stable).as_deref());
    for (index, frame) in parsed.frames.iter().take(MAX_FRAMES).enumerate() {
        let key = format!("frame{index}");
        field(&key, Some(&frame.stable()));
    }
    let hash = blake3::hash(stable.as_bytes()).to_hex();
    hash[..16].to_owned()
}

fn normalize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut space = false;
    for c in value.trim().chars() {
        if c.is_whitespace() {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.extend(c.to_lowercase());
        }
    }
    out.trim_matches(|c| matches!(c, '`' | '"' | '\'' | '.' | ','))
        .to_owned()
}

// ---------------------------------------------------------------------------
// What to do about it

struct Advice {
    id: &'static str,
    title: &'static str,
    cause: &'static str,
    steps: &'static [&'static str],
    confidence: &'static str,
    doc: &'static str,
    doc_label: &'static str,
}

const DOC: &str =
    "https://github.com/larpcity/larp/blob/main/docs/troubleshooting-and-crashes.md";

const DEVICE_REMOVED: Advice = Advice {
    id: "device-removed",
    title: "GPU device removed (`0x887A0005`) — cause not established",
    cause: "`0x887A0005` is DXGI_ERROR_DEVICE_REMOVED, a generic status: Windows or the driver reset the device. On its own it does not show why (shader-heap pressure, a hung command, a driver reset, or hardware).",
    steps: &[
        "Collect evidence before changing driver settings: run once with `set LARP_D3D12_DRED=1`, reproduce, then attach the new `zip-logs` output and the driver's removal reason.",
        "The log's DRED breadcrumbs, page fault, and `TdrLevel`/`TdrDelay`/`TdrDdiDelay` lines name where the removal happened.",
        "Do not raise a driver heap budget by default: the heap-specific advice applies only when the log shows shader-heap or allocation evidence.",
        "If the removal is during world entry on an AMD or 8-12 GB card, see the guide's memory-pressure checks.",
    ],
    confidence: "medium",
    doc: DOC,
    doc_label: "Troubleshooting §2A — generic device removal",
};

const DEVICE_REMOVED_HEAP: Advice = Advice {
    id: "device-removed-heap",
    title: "GPU device removed (`0x887A0005`) — confirmed shader-heap/allocation pressure",
    cause: "The log has DRED or allocation/heap evidence for the removal: for example no list was in flight and no page fault with a shader-heap diagnostic, an explicit heap-budget message, or an allocation failure. This is the case where NVIDIA's default 512 MiB shader heap can fill up once the game loads its ray-tracing and compute pipelines.",
    steps: &[
        "NVIDIA: run `larp.exe nv-profile --mb 2048` (or `--mb 1024` on an 8 GB card) from an Administrator PowerShell, then check it with `larp.exe nv-profile`.",
        "Enable Resizable BAR in the BIOS and Hardware-Accelerated GPU Scheduling in Windows Graphics settings.",
        "If the evidence names VRAM allocation pressure instead, use `series-s.cmd`, set `stream_budget = 2500`, and delete `Larp\\cache` on AMD or low-VRAM cards.",
        "Re-run once with `set LARP_D3D12_DRED=1` and attach the new `zip-logs` if it persists.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §2A — confirmed shader-heap pressure",
};

const DEVICE_HUNG: Advice = Advice {
    id: "device-hung",
    title: "GPU device hung (`0x887A0006`)",
    cause: "The GPU stopped responding to a command and Windows ended the device. The removal reason and DRED data in `play.log` say which command was in flight.",
    steps: &[
        "Run once with `set LARP_D3D12_DRED=1`, reproduce, then run `larp.exe zip-logs` and `larp.exe diagnose` on the new ZIP.",
        "Only if the log confirms shader-heap or allocation pressure does the heap-specific device-removed advice apply; otherwise do not raise the shader heap.",
        "AMD: use `series-s.cmd`, set `stream_budget = 2500`, and try the latest `-amd` build.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §2A — device removed/hung",
};

const ACCESS_VIOLATION: Advice = Advice {
    id: "access-violation",
    title: "Access violation (`0xC0000005`)",
    cause: "The title or a driver wrote to memory it does not own. Without the faulting module in `crashes.log`, the cause is not established; do not attribute it to a graphics driver on the GPU model alone.",
    steps: &[
        "Attach `crashes.log`/`zip-logs`: the `#0 <module>+0x...` line names the faulting code.",
        "If it names `amdxc64.dll` on an RX 9060 XT, RX 9070 or RX 9070 XT, the AMD compiler advice applies: update larp and delete `Larp\\cache`.",
        "If it names another module or no module was parsed, report that module and offset; update larp and try `series-s.cmd` as general checks.",
    ],
    confidence: "medium",
    doc: DOC,
    doc_label: "Troubleshooting §2B — access violation",
};

const AMD_ACCESS_VIOLATION: Advice = Advice {
    id: "amd-access-violation",
    title: "AMD shader-compiler crash (`0xC0000005` in `amdxc64.dll`)",
    cause: "AMD's `amdxc64.dll` shader compiler crashed while compiling a shader on an RX 9060 XT, RX 9070 or RX 9070 XT. Previously cached DXIL from before the translator fix keeps triggering the same null-pointer crashes.",
    steps: &[
        "Replace `Larp\\bin\\larp.exe` with the latest build (Enhanced v2 or newer).",
        "Delete the entire `Larp\\cache` folder: cached DXIL from before the fix is still fed to `amdxc64.dll` otherwise.",
        "Launch `series-s.cmd`.",
        "If one new shader still faults, skip it with `LARP_LEAVE_OUT=<16-char hex shader hash>`.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §2B — access violation on AMD RX 9060 XT/9070",
};

const ABORT: Advice = Advice {
    id: "abort",
    title: "WaterTarget abort (`0xC0000409`)",
    cause: "The layer stopped with `WaterTarget: no host copy of the texture; stopping` because it could not make the host D3D12 texture/readback copy. Laptops with an integrated GPU are the most common cause: Windows started `larp.exe` on the iGPU instead of the dedicated card. Tight VRAM on 6-8 GB cards is the other.",
    steps: &[
        "Windows Settings → System → Display → Graphics → add `Larp\\bin\\larp.exe` → set it to High performance.",
        "Launch `series-s.cmd`.",
        "Set `stream_budget = 2000` in `options.ini` (or `2500` on a card with more headroom).",
        "Set the Windows pagefile to System managed, or at least twice the installed RAM, on an SSD with free space.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §2C — WaterTarget abort",
};

const BREAKPOINT: Advice = Advice {
    id: "breakpoint",
    title: "Unmapped breakpoint (`0x80000003`)",
    cause: "The game hit one of its own `int3` assertions at an offset that is not in the known table. This is an unmapped breakpoint: the offset alone does not name the cause.",
    steps: &[
        "Open `data\\7952987A\\crashes.log` and read the exact `+0x...` offset of frame `#0`.",
        "Attach the full `zip-logs` archive and that offset, with what you were doing when it crashed.",
        "Do not assume a known cause from a nearby offset; the unmapped breakpoint needs its own report.",
    ],
    confidence: "medium",
    doc: DOC,
    doc_label: "Troubleshooting §3 — breakpoint offsets",
};

const MISSING_TTDB: Advice = Advice {
    id: "missing-ttdb",
    title: "Breakpoint at `+0x3e42541` — missing `ttdb_graphics.ttpf`",
    cause: "The game folder is incomplete: `data\\ttdb\\graphics\\ttdb_graphics.ttpf` (34,411,776 bytes) is missing. Entering the world asks for a graphics texture-database key and hits the assertion.",
    steps: &[
        "Check `<game_dir>\\data\\ttdb\\graphics\\ttdb_graphics.ttpf` (34,411,776 bytes) and restore it from a complete game package.",
        "Confirm `Larp\\game-dir.txt` points at that complete folder, then rerun `configure.cmd` or the launcher.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §3 — +0x3e42541",
};

const BAD_RESOLUTION: Advice = Advice {
    id: "resolution-breakpoint",
    title: "Breakpoint at `+0x247af2d` — unsupported output resolution",
    cause: "An older build or an unsupported custom `resolution` asserted the UI render-target pool check at startup.",
    steps: &[
        "Update to a build that supports 2560x1440, 1920x1080, 1664x936, 1280x720, 3440x1440 and 5120x1440.",
        "Or delete `resolution = ...` from `data\\7952987A\\settings.ini` to use the console preset.",
        "Lower `Upscaler Scale` in the F10 menu (Quality/Balanced/Performance) to reduce internal render load.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §3 — +0x247af2d",
};

const SERIES_S_DLAA: Advice = Advice {
    id: "series-s-dlaa",
    title: "Breakpoint at `+0x2219650` — Series S boot-screen crash (native 1080p DLAA)",
    cause: "Crashes during the boot screens on Series S: Series S mode does not support native `1920x1080` DLAA (`upscaler_scale = 1.0`).",
    steps: &[
        "Set `upscaler_scale` to `quality` (0.67) or `performance` (0.5) in `data\\7952987A\\settings.ini`.",
        "Or launch with `series-x.cmd`.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §3 — +0x2219650",
};

const MISSING_RPF: Advice = Advice {
    id: "missing-rpf",
    title: "Breakpoint at `+0x2237178`/`+0x2237320` — package mount failure within 1 second",
    cause: "Crashes within 1 second (`System Init`, `Frame 0`) because the package mount failed: `appdata0.rpf` is missing, corrupted, renamed (for example `appdata0 (1).rpf`), or `game_scarlett_master.exe` is above the `.rpf` files.",
    steps: &[
        "Keep `game_scarlett_master.exe` in the exact same folder as `appdata0.rpf` and the other `.rpf` archives.",
        "Re-run `configure.cmd` and relaunch.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §3 — +0x2237178",
};

const TRUNCATED_RPF: Advice = Advice {
    id: "truncated-rpf",
    title: "Breakpoint at `+0x1ce6e13`/`+0x29defb1` — truncated `.rpf` during boot/loading",
    cause: "Crashes during boot or 1-4 minutes into the loading screen: a `.rpf` file is truncated or zero-filled, usually from an interrupted copy or extraction that still shows the expected size.",
    steps: &[
        "Re-verify the game files and re-copy the damaged `.rpf` files from the original backup.",
        "Check `pack\\story000_restofworld\\story000_restofworld.rpf` and `levels.rpf` first.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §3 — +0x1ce6e13",
};

const AUDIO_CRASH: Advice = Advice {
    id: "audio-breakpoint",
    title: "Breakpoint at `+0x4dcbc9d` — no usable audio output (~15 seconds after launch)",
    cause: "Crashes about 15 seconds after launch (`Frame 82`): the game could not set up a spatial-audio playback device and an audio-thread lock was never released. This is fixed in current builds; an old build still hits the assertion.",
    steps: &[
        "Update `larp.exe` to the latest build.",
        "If it still happens, set the default playback device's Spatial sound to Windows Sonic once, then back to Off, and relaunch.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §3 — +0x4dcbc9d",
};

const WATCHDOG: Advice = Advice {
    id: "watchdog",
    title: "Breakpoint at `+0x2215c35`/`+0x23cf683` — 30-second freeze then crash",
    cause: "A freeze for about 30 seconds followed by a crash: the title's 30-second hang watchdog fired because the main loop stalled, usually during first-time shader compilation or a disk I/O stall.",
    steps: &[
        "Simply relaunch: already-compiled pipelines in `Larp\\cache` are kept, so the next start continues where it stopped.",
        "To see what stalled, run with `set LARP_STACKS_AT_KILL=1`.",
        "To ride out a stall, `set LARP_TITLE_WATCHDOG=0` (a real hang then stays a hang instead of ending by itself).",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §3 — watchdog offsets",
};

const SHADER_REPLACE: Advice = Advice {
    id: "shader-replace",
    title: "Missing replacement shaders",
    cause: "`larp.exe` was started outside the Larp runtime folder, so it could not find `shader-replace\\`. The layer refuses to run without its replacement shaders unless told to.",
    steps: &[
        "Copy `larp.exe` into the full package's `Larp\\bin\\` folder, beside `shader-replace\\`, `dlss\\` and `fsr\\`.",
        "Start the game with `series-s.cmd` or `series-x.cmd`.",
        "For a source build, set `LARP_SHADER_REPLACE=<folder>` or `LARP_SHADER_REPLACE=0`.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §2D — no replacement shaders",
};

const CACHE: Advice = Advice {
    id: "cache",
    title: "Incomplete or stale shader/pipeline cache",
    cause: "The log has a cache or pipeline message (corrupt, stale, refused, or translated afresh). Old DXIL or pipeline blobs from before a translator/driver update are being fed to the driver.",
    steps: &[
        "Delete the whole `Larp\\cache` folder, then relaunch from the same `Larp` folder as before.",
        "Do not alternate between two extracts; `cache\\` lives beside `larp.exe`.",
        "If the cache is on another drive, copy the existing files instead of moving the folder.",
        "Under Wine/Proton, set `LARP_PIPELINE_BLOBS=0` for one run.",
    ],
    confidence: "medium",
    doc: DOC,
    doc_label: "Troubleshooting §4 — pipelines compile again",
};

const DXR: Advice = Advice {
    id: "dxr",
    title: "Unsupported ray-tracing tier",
    cause: "The host GPU does not meet the game's DirectX 12 Ultimate requirement (DXR tier 1.1, Shader Model 6.6, mesh shaders). GTX 10-series and GTX 16-series cards are not supported.",
    steps: &[
        "Use an RTX 20-series or newer NVIDIA card, or an AMD RDNA 2 (RX 6000) or newer card.",
        "Update the GPU driver; a driver update can add features but cannot add hardware ray tracing.",
        "Do not report this as a layer bug unless the GPU is on the supported list.",
    ],
    confidence: "high",
    doc: DOC,
    doc_label: "Troubleshooting §4 — GPUs without DXR",
};

const STALL: Advice = Advice {
    id: "stall",
    title: "The layer reported a frame stall",
    cause: "The stall observer found threads waiting at a lock, fence or pipeline (often `CardWait`, `PipelineWait` or a first-time compile). If it preceded a device removal, the removal is the real cause.",
    steps: &[
        "Check whether the same log also has `device removed`/`0x887A0005`; if so, fix that first.",
        "Relaunch: already-compiled pipelines are kept, so a first-time compile stall usually clears.",
        "For more detail, run with `set LARP_STALL_S=60` and `set LARP_STACKS_AT_KILL=1`, and attach `Larp\\data\\stalls.log`.",
    ],
    confidence: "medium",
    doc: DOC,
    doc_label: "Troubleshooting §3 — watchdog offsets",
};

fn causes_of(parsed: &Parsed) -> Vec<Cause> {
    let offset_advice = parsed.fault.as_ref().and_then(advice_for_offset);
    let code = parsed
        .exception_code
        .or(parsed.exit_code.map(|code| code as u32));
    let amd_advice = (code == Some(0xC000_0005) && amd_compiler_module(parsed))
        .then_some(&AMD_ACCESS_VIOLATION);
    let code_advice =
        amd_advice.or(code.and_then(|code| advice_for_code(code, parsed.signals.heap_capacity)));
    let scanned = parsed.codes.iter().find_map(|code| {
        u32::from_str_radix(code.trim_start_matches("0x"), 16)
            .ok()
            .and_then(|value| advice_for_code(value, parsed.signals.heap_capacity))
    });

    // Strongest evidence first: a mapped fault offset, then the exception or
    // exit code, then any known code on a crash line, then device and
    // workaround signals.
    let primary = offset_advice
        .or(code_advice)
        .or(scanned)
        .or_else(|| {
            parsed
                .signals
                .device_removed
                .then(|| device_removal_advice(parsed))
        })
        .or_else(|| parsed.signals.device_hung.then_some(&DEVICE_HUNG))
        .or_else(|| parsed.signals.shader_replace.then_some(&SHADER_REPLACE))
        .or_else(|| parsed.signals.cache.then_some(&CACHE))
        .or_else(|| parsed.signals.dxr.then_some(&DXR))
        .or_else(|| {
            (parsed.signals.stall || parsed.signals.card_wait).then_some(&STALL)
        });
    let Some(primary) = primary else {
        return Vec::new();
    };
    // A device removal found only as a line is a signal, not as strong as a
    // parsed code.
    let signal_only = offset_advice.is_none() && code_advice.is_none() && scanned.is_none();
    let confidence = if signal_only && matches!(primary.id, "device-removed" | "device-hung") {
        "medium"
    } else {
        primary.confidence
    };
    let mut out = vec![Cause {
        advice: primary,
        confidence,
    }];
    // A specific mapped offset already explains the breakpoint; its generic
    // entry is a duplicate and never appears with it. The same holds for the
    // generic access violation once the AMD compiler crash is named.
    let suppress_breakpoint = offset_advice.is_some();
    let suppress_access_violation = primary.id == AMD_ACCESS_VIOLATION.id;

    if let Some(advice) = code_advice {
        push_other(&mut out, advice, suppress_breakpoint, suppress_access_violation);
    }
    for code in &parsed.codes {
        if let Some(value) = u32::from_str_radix(code.trim_start_matches("0x"), 16).ok()
            && let Some(advice) = advice_for_code(value, parsed.signals.heap_capacity)
        {
            push_other(&mut out, advice, suppress_breakpoint, suppress_access_violation);
        }
    }
    if parsed.signals.device_removed {
        push_other(
            &mut out,
            device_removal_advice(parsed),
            suppress_breakpoint,
            suppress_access_violation,
        );
    }
    if parsed.signals.device_hung {
        push_other(&mut out, &DEVICE_HUNG, suppress_breakpoint, suppress_access_violation);
    }
    if parsed.signals.shader_replace {
        push_other(&mut out, &SHADER_REPLACE, suppress_breakpoint, suppress_access_violation);
    }
    if parsed.signals.cache {
        push_other(&mut out, &CACHE, suppress_breakpoint, suppress_access_violation);
    }
    if parsed.signals.dxr {
        push_other(&mut out, &DXR, suppress_breakpoint, suppress_access_violation);
    }
    if parsed.signals.stall || parsed.signals.card_wait {
        push_other(&mut out, &STALL, suppress_breakpoint, suppress_access_violation);
    }
    out
}

/// Adds a non-primary signal with a lower confidence. The generic breakpoint
/// is left out when a specific offset already explained the breakpoint, and
/// the generic access violation when the AMD compiler crash already explains
/// it.
fn push_other(
    out: &mut Vec<Cause>,
    advice: &'static Advice,
    suppress_breakpoint: bool,
    suppress_access_violation: bool,
) {
    if suppress_breakpoint && advice.id == BREAKPOINT.id {
        return;
    }
    if suppress_access_violation && advice.id == ACCESS_VIOLATION.id {
        return;
    }
    let confidence = if advice.confidence == "high" {
        "medium"
    } else {
        "low"
    };
    push_cause(out, advice, confidence);
}

fn push_cause(out: &mut Vec<Cause>, advice: &'static Advice, confidence: &'static str) {
    if !out.iter().any(|cause| cause.advice.id == advice.id) {
        out.push(Cause { advice, confidence });
    }
}

fn amd_compiler_module(parsed: &Parsed) -> bool {
    let module = parsed
        .fault
        .as_ref()
        .and_then(|frame| frame.module.as_deref())
        .or_else(|| {
            parsed
                .frames
                .first()
                .and_then(|frame| frame.module.as_deref())
        });
    module.is_some_and(|module| module.to_ascii_lowercase().contains("amdxc64"))
}

fn device_removal_advice(parsed: &Parsed) -> &'static Advice {
    if parsed.signals.heap_capacity {
        &DEVICE_REMOVED_HEAP
    } else {
        &DEVICE_REMOVED
    }
}

fn advice_for_code(code: u32, heap_capacity: bool) -> Option<&'static Advice> {
    match code {
        0x887A_0005 => Some(if heap_capacity {
            &DEVICE_REMOVED_HEAP
        } else {
            &DEVICE_REMOVED
        }),
        0x887A_0006 => Some(&DEVICE_HUNG),
        0xC000_0005 => Some(&ACCESS_VIOLATION),
        0xC000_0409 => Some(&ABORT),
        0x8000_0003 => Some(&BREAKPOINT),
        _ => None,
    }
}

fn advice_for_offset(frame: &Frame) -> Option<&'static Advice> {
    if frame
        .module
        .as_deref()
        .is_some_and(|module| !module.to_ascii_lowercase().contains("larp-image"))
    {
        return None;
    }
    match frame.offset.to_ascii_lowercase().as_str() {
        "0x3e42541" => Some(&MISSING_TTDB),
        "0x247af2d" => Some(&BAD_RESOLUTION),
        "0x2219650" => Some(&SERIES_S_DLAA),
        "0x2237178" | "0x2237320" => Some(&MISSING_RPF),
        "0x1ce6e13" | "0x29defb1" => Some(&TRUNCATED_RPF),
        "0x4dcbc9d" => Some(&AUDIO_CRASH),
        "0x2215c35" | "0x23cf683" => Some(&WATCHDOG),
        _ => None,
    }
}

fn signature_of(parsed: &Parsed) -> String {
    let mut parts = Vec::new();
    if let Some(code) = parsed.exception_code {
        parts.push(format!("exception 0x{code:08X}"));
    }
    if let Some(code) = parsed.exit_code {
        parts.push(format!("exit {code}"));
    }
    if let Some(fault) = &parsed.fault {
        parts.push(fault.text());
    }
    if parts.is_empty() {
        parts.push("no crash signature".to_owned());
    }
    parts.join(", ")
}

/// Exit code, exception code, faulting module/offset, DRED/device-removed,
/// or a crash line: the evidence a fingerprint needs. An empty `crashes.log`
/// (or a settings-only input) has none.
fn has_crash_evidence(parsed: &Parsed) -> bool {
    parsed.exit_code.is_some()
        || parsed.exception_code.is_some()
        || parsed.fault.is_some()
        || parsed.signals.device_removed
        || parsed.signals.device_hung
        || parsed.signals.dred
        || parsed.signals.crash_line
}

fn missing_info(loaded: &Loaded, parsed: &Parsed) -> Vec<String> {
    let mut missing = Vec::new();
    if loaded.log_count() == 0 {
        missing.push(
            "No larp logs found (expected `play.log`, `system.log` or `crashes.log`).".to_owned(),
        );
    }
    if loaded.log_count() > 0 && loaded.play.is_empty() && loaded.system.is_empty() {
        missing.push(
            "No `play.log`/`system.log`: build, console, GPU and driver lines may be absent."
                .to_owned(),
        );
    }
    if parsed.gpu.is_none() && parsed.gpu_device.is_none() {
        missing.push("No GPU/adapter line: ask for the GPU model and VRAM.".to_owned());
    }
    if parsed.driver.is_none() {
        missing
            .push("No driver version: ask for it (NVIDIA/AMD control panel or dxdiag).".to_owned());
    }
    if loaded.configs.is_empty() {
        missing.push("No `settings.ini`, `options.ini` or `controls.ini`: ask for the Larp folder's INI files.".to_owned());
    }
    if !has_crash_evidence(parsed) {
        missing.push(
            "No exit code, exception, fault or crash line: reproduce the failure, then run `larp.exe zip-logs`.".to_owned(),
        );
    }
    if parsed.cpu.is_none() || parsed.ram.is_none() || parsed.os.is_none() {
        missing.push("CPU/RAM/OS are not in the logs: ask for them in the issue.".to_owned());
    }
    missing
}

// ---------------------------------------------------------------------------
// Output: Markdown for a GitHub comment

fn render_markdown(report: &Report) -> String {
    let mut out = String::new();
    out.push_str("## Larp diagnosis\n\n");
    if let Some(fingerprint) = &report.fingerprint {
        out.push_str(&format!("fingerprint {fingerprint}\n\n"));
    }

    if let Some(build) = build_line(report) {
        out.push_str(&format!("- **Build:** {build}\n"));
    }
    if let Some(console) = &report.console {
        out.push_str(&format!("- **Console:** {console}\n"));
    }
    if let Some(gpu) = gpu_line(report) {
        out.push_str(&format!("- **GPU:** {gpu}\n"));
    }
    if let Some(driver) = &report.driver {
        out.push_str(&format!("- **Driver:** {driver}\n"));
    }
    if let Some(launcher) = &report.launcher {
        out.push_str(&format!("- **Launcher:** {launcher}\n"));
    }
    if let Some(profile) = &report.profile {
        out.push_str(&format!("- **Profile:** {profile}\n"));
    }
    if !report.settings.is_empty() {
        out.push_str(&format!("- **Settings:** {}\n", report.settings.join(", ")));
    }
    if let Some(code) = report.exit_code {
        let hex = format!("0x{:08X}", code as u32);
        out.push_str(&format!("- **Exit:** {code} (`{hex}`)\n"));
    }
    if let Some(code) = report.exception_code {
        out.push_str(&format!("- **Exception:** `0x{code:08X}`\n"));
    }
    if let Some(fault) = &report.fault {
        out.push_str(&format!("- **Fault:** `{}`\n", fault.text()));
    }
    if !report.frames.is_empty() {
        let frames: Vec<_> = report
            .frames
            .iter()
            .enumerate()
            .map(|(index, frame)| format!("`#{index} {}`", frame.text()))
            .collect();
        out.push_str(&format!("- **Frames:** {}\n", frames.join(", ")));
    }
    if report.crash_evidence {
        out.push_str(&format!("- **Signature:** {}\n", report.signature));
    }

    if let Some(primary) = report.causes.first() {
        out.push_str(&format!(
            "\n### Primary cause: {}\n\n",
            primary.advice.title
        ));
        out.push_str(&format!("**Confidence:** {}\n\n", primary.confidence));
        out.push_str(primary.advice.cause);
        out.push_str("\n\n**Next steps:**\n\n");
        for (index, step) in primary.advice.steps.iter().enumerate() {
            out.push_str(&format!("{}. {step}\n", index + 1));
        }
        out.push_str(&format!(
            "\nDocs: [{}]({})\n",
            primary.advice.doc_label, primary.advice.doc
        ));

        let others = &report.causes[1..];
        if !others.is_empty() {
            out.push_str("\n### Other signals in these logs\n\n");
            out.push_str("These were detected too, but they are not the primary cause.\n\n");
            for other in others.iter().take(MAX_OTHER_SIGNALS) {
                out.push_str(&format!(
                    "- **{}** (confidence {}): {}\n",
                    other.advice.title,
                    other.confidence,
                    first_sentence(&other.advice.cause)
                ));
            }
            if others.len() > MAX_OTHER_SIGNALS {
                out.push_str(&format!(
                    "\n{} more signal(s) are in the JSON (`--json`).\n",
                    others.len() - MAX_OTHER_SIGNALS
                ));
            }
        }
    }
    if report.causes.is_empty() {
        if report.crash_evidence {
            out.push_str("\n### No known cause matched\n\n");
            out.push_str(
                "This crash is not in the troubleshooting guide yet. Attach the whole `zip-logs` archive, \
                 the GPU model and driver, and the CPU/RAM/OS. For a device removal, run once with \
                 `set LARP_D3D12_DRED=1` and attach that `play.log`.\n",
            );
            out.push_str(&format!("\nDocs: [Troubleshooting]({DOC})\n"));
        } else {
            out.push_str("\n### No crash evidence found\n\n");
            out.push_str(
                "No exit code, exception, faulting module/offset, DRED/device-removed line, or crash line \
                 was found, so there is no signature or fingerprint. If the run failed, reproduce it and \
                 attach `play.log` and `crashes.log` from `larp.exe zip-logs`.\n",
            );
        }
    }

    if !report.missing.is_empty() {
        out.push_str("\n### Missing information\n\n");
        for item in &report.missing {
            out.push_str(&format!("- {item}\n"));
        }
    }
    if !report.notable.is_empty() {
        out.push_str("\n<details><summary>Log signals</summary>\n\n");
        for line in &report.notable {
            let line = line.replace('`', "'");
            out.push_str(&format!("- `{line}`\n"));
        }
        out.push_str("\n</details>\n");
    }
    if !report.warnings.is_empty() {
        out.push_str("\n### Notes\n\n");
        for warning in &report.warnings {
            out.push_str(&format!("- {warning}\n"));
        }
    }
    out
}

fn first_sentence(text: &str) -> &str {
    let text = text.trim();
    text.find(". ")
        .map_or(text, |at| &text[..=at])
}

fn build_line(report: &Report) -> Option<String> {
    match (&report.build_label, &report.build_hash) {
        (Some(label), Some(hash)) => Some(format!("{label} (`{hash}`)")),
        (Some(label), None) => Some(label.clone()),
        (None, Some(hash)) => Some(format!("`{hash}`")),
        (None, None) => None,
    }
}

fn gpu_line(report: &Report) -> Option<String> {
    let device = report.gpu_device.as_deref().or(report.gpu.as_deref())?;
    let mut parts = Vec::new();
    if let Some(vendor) = &report.gpu_vendor {
        // Do not repeat a vendor the model name already has.
        if !device.to_ascii_lowercase().contains(&vendor.to_ascii_lowercase()) {
            parts.push(vendor.clone());
        }
    }
    if let Some(vram) = report.gpu_vram_mb {
        parts.push(format!("{vram} MB"));
    }
    if parts.is_empty() {
        Some(device.to_owned())
    } else {
        Some(format!("{device} ({})", parts.join(", ")))
    }
}

// ---------------------------------------------------------------------------
// Output: stable JSON

fn render_json(report: &Report) -> String {
    let signals = Json::Obj(vec![
        ("device_removed", Json::Bool(report.signals.device_removed)),
        ("device_hung", Json::Bool(report.signals.device_hung)),
        ("dred", Json::Bool(report.signals.dred)),
        ("heap_capacity", Json::Bool(report.signals.heap_capacity)),
        ("card_wait", Json::Bool(report.signals.card_wait)),
        ("stall", Json::Bool(report.signals.stall)),
        ("cache", Json::Bool(report.signals.cache)),
        ("shader_replace", Json::Bool(report.signals.shader_replace)),
        ("dxr", Json::Bool(report.signals.dxr)),
        ("crash_line", Json::Bool(report.signals.crash_line)),
    ]);
    let fault = report.fault.as_ref().map_or(Json::Null, |fault| {
        Json::Obj(vec![
            ("module", optional(fault.module.as_deref())),
            ("offset", Json::Str(fault.offset.clone())),
        ])
    });
    let crash = Json::Obj(vec![
        ("evidence", Json::Bool(report.crash_evidence)),
        ("signature", Json::Str(report.signature.clone())),
        ("exit_code", report.exit_code.map_or(Json::Null, Json::Int)),
        (
            "exit_code_hex",
            report.exit_code.map_or(Json::Null, |code| {
                Json::Str(format!("0x{:08X}", code as u32))
            }),
        ),
        (
            "exception_code",
            report
                .exception_code
                .map_or(Json::Null, |code| Json::Str(format!("0x{code:08X}"))),
        ),
        ("fault", fault),
        (
            "frames",
            Json::Arr(
                report
                    .frames
                    .iter()
                    .map(|frame| Json::Str(frame.text()))
                    .collect(),
            ),
        ),
        (
            "notable",
            Json::Arr(
                report
                    .notable
                    .iter()
                    .map(|line| Json::Str(line.clone()))
                    .collect(),
            ),
        ),
        ("signals", signals),
    ]);
    let causes = Json::Arr(
        report
            .causes
            .iter()
            .enumerate()
            .map(|(index, cause)| {
                Json::Obj(vec![
                    ("id", Json::Str(cause.advice.id.to_owned())),
                    (
                        "role",
                        Json::Str(if index == 0 { "primary" } else { "other" }.to_owned()),
                    ),
                    ("title", Json::Str(cause.advice.title.to_owned())),
                    ("confidence", Json::Str(cause.confidence.to_owned())),
                    ("cause", Json::Str(cause.advice.cause.to_owned())),
                    (
                        "steps",
                        Json::Arr(
                            cause
                                .advice
                                .steps
                                .iter()
                                .map(|step| Json::Str((*step).to_owned()))
                                .collect(),
                        ),
                    ),
                    ("doc", Json::Str(cause.advice.doc.to_owned())),
                ])
            })
            .collect(),
    );
    let json = Json::Obj(vec![
        ("schema", Json::Int(1)),
        ("input", Json::Str(report.input.to_owned())),
        (
            "files",
            Json::Arr(
                report
                    .files
                    .iter()
                    .map(|name| Json::Str(name.clone()))
                    .collect(),
            ),
        ),
        ("fingerprint", report.fingerprint.as_ref().map_or(Json::Null, |fingerprint| {
            Json::Str(fingerprint.clone())
        })),
        (
            "system",
            Json::Obj(vec![
                ("build", optional(report.build_label.as_deref())),
                ("build_hash", optional(report.build_hash.as_deref())),
                ("console", optional(report.console.as_deref())),
                ("gpu", optional(report.gpu.as_deref())),
                ("gpu_vendor", optional(report.gpu_vendor.as_deref())),
                ("gpu_device", optional(report.gpu_device.as_deref())),
                (
                    "gpu_vram_mb",
                    report
                        .gpu_vram_mb
                        .map_or(Json::Null, |vram| Json::Int(vram as i64)),
                ),
                ("driver", optional(report.driver.as_deref())),
                ("cpu", optional(report.cpu.as_deref())),
                ("ram", optional(report.ram.as_deref())),
                ("os", optional(report.os.as_deref())),
                ("launcher", optional(report.launcher.as_deref())),
                ("profile", optional(report.profile.as_deref())),
            ]),
        ),
        (
            "settings",
            Json::Arr(
                report
                    .settings
                    .iter()
                    .map(|setting| Json::Str(setting.clone()))
                    .collect(),
            ),
        ),
        ("crash", crash),
        ("causes", causes),
        (
            "missing",
            Json::Arr(
                report
                    .missing
                    .iter()
                    .map(|item| Json::Str(item.clone()))
                    .collect(),
            ),
        ),
        (
            "warnings",
            Json::Arr(
                report
                    .warnings
                    .iter()
                    .map(|warning| Json::Str(warning.clone()))
                    .collect(),
            ),
        ),
    ]);
    let mut out = String::new();
    render_json_value(&json, 0, &mut out);
    out.push('\n');
    out
}

fn optional(value: Option<&str>) -> Json {
    value.map_or(Json::Null, |value| Json::Str(value.to_owned()))
}

enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(&'static str, Json)>),
}

fn render_json_value(value: &Json, indent: usize, out: &mut String) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Json::Int(value) => out.push_str(&value.to_string()),
        Json::Str(value) => out.push_str(&json_string(value)),
        Json::Arr(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                render_json_value(item, indent + 1, out);
                if index + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push(']');
        }
        Json::Obj(fields) => {
            if fields.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (index, (name, field)) in fields.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                out.push_str(&json_string(name));
                out.push_str(": ");
                render_json_value(field, indent + 1, out);
                if index + 1 < fields.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push('}');
        }
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------
// Tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("larp-diagnose-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    fn loaded(files: &[(&str, &str)]) -> Loaded {
        let mut loaded = Loaded::new("file");
        for (name, text) in files {
            loaded.add(name.to_string(), text);
        }
        loaded
    }

    fn play(exit: i64, extra: &str) -> String {
        format!(
            "build          1.0.2.1 (b99f876b74d4a77f)\n\
             console        Xbox Series X\n\
             2026-12-06T12:00:00.123456Z  INFO larp_gpu::host: host device: selected high-performance adapter adapter=\"NVIDIA GeForce RTX 5090\" vendor=0x10de vram_mb=32607\n\
             {extra}\n\
             title exited with {exit}\n"
        )
    }

    fn crash(code: &str, offset: &str) -> String {
        format!(
            "unix time 1765000000, process 4242\n\
             larp: unhandled exception {code} at larp-image-b99f876b74d4a77f.dll+{offset} (read 0x0: nothing mapped there)\n\
             rax 0x0 rbx 0x0\n\
             #0  larp-image-b99f876b74d4a77f.dll+{offset}\n\
             #1  larp-image-b99f876b74d4a77f.dll+0x247af2d\n\
             #2  ntdll.dll+0x1234\n"
        )
    }

    fn sample(code: &str, exit: i64, offset: &str) -> Loaded {
        loaded(&[
            ("logs/play.log", &play(exit, "")),
            ("data/7952987A/crashes.log", &crash(code, offset)),
        ])
    }

    fn cause_ids(report: &Report) -> Vec<&'static str> {
        report.causes.iter().map(|cause| cause.advice.id).collect()
    }

    #[test]
    fn known_codes_map_to_causes() {
        for (code, exit, offset, id) in [
            ("0x887A0005", -2005270523, "0x1234", "device-removed"),
            ("0x887A0006", -2005270522, "0x1234", "device-hung"),
            ("0xC0000005", -1073741819, "0x1234", "access-violation"),
            ("0x80000003", -2147483645, "0x3e42541", "missing-ttdb"),
            (
                "0x80000003",
                -2147483645,
                "0x247af2d",
                "resolution-breakpoint",
            ),
            ("0x80000003", -2147483645, "0x2219650", "series-s-dlaa"),
            ("0x80000003", -2147483645, "0x2237178", "missing-rpf"),
            ("0x80000003", -2147483645, "0x2237320", "missing-rpf"),
            ("0x80000003", -2147483645, "0x1ce6e13", "truncated-rpf"),
            ("0x80000003", -2147483645, "0x29defb1", "truncated-rpf"),
            ("0x80000003", -2147483645, "0x4dcbc9d", "audio-breakpoint"),
            ("0x80000003", -2147483645, "0x2215c35", "watchdog"),
            ("0x80000003", -2147483645, "0x23cf683", "watchdog"),
        ] {
            let report = analyze(&sample(code, exit, offset));
            let ids = cause_ids(&report);
            assert_eq!(ids.first().copied(), Some(id), "{code}/{offset}: {ids:?}");
            assert!(!ids.contains(&"breakpoint"), "{code}/{offset}: {ids:?}");
        }
        let abort = analyze(&loaded(&[(
            "logs/play.log",
            &play(
                -1073740791,
                "WaterTarget: no host copy of the texture; stopping",
            ),
        )]));
        let ids = cause_ids(&abort);
        assert_eq!(ids, vec!["abort"], "{ids:?}");
        assert!(abort.causes[0].advice.title.contains("WaterTarget"));
        assert!(
            abort.causes[0]
                .advice
                .steps
                .iter()
                .any(|step| step.contains("stream_budget = 2000"))
        );
    }

    #[test]
    fn amd_compiler_crash_is_named_only_when_the_module_is_named() {
        let module = analyze(&loaded(&[
            ("logs/play.log", &play(-1073741819, "")),
            (
                "data/7952987A/crashes.log",
                "larp: unhandled exception 0xC0000005 at amdxc64.dll+0x1234\n",
            ),
        ]));
        assert_eq!(
            cause_ids(&module),
            vec!["amd-access-violation"],
            "{:?}",
            cause_ids(&module)
        );
        assert!(module.causes[0].advice.title.contains("amdxc64"));

        // An AMD GPU name alone does not identify the crash module.
        let gpu = analyze(&loaded(&[(
            "logs/play.log",
            &play(
                -1073741819,
                "2026-12-06T12:00:00.000000Z INFO larp_gpu::host: host device: selected high-performance adapter adapter=\"AMD Radeon RX 9070 XT\" vendor=0x1002 vram_mb=16384",
            ),
        )]));
        assert_eq!(
            cause_ids(&gpu),
            vec!["access-violation"],
            "{:?}",
            cause_ids(&gpu)
        );
        assert!(!gpu.causes[0].advice.title.contains("amdxc64"));

        // A crash in a non-AMD module is generic too.
        let other = analyze(&sample("0xC0000005", -1073741819, "0x1234"));
        assert_eq!(
            cause_ids(&other),
            vec!["access-violation"],
            "{:?}",
            cause_ids(&other)
        );
    }

    #[test]
    fn generic_device_removed_does_not_assert_the_shader_heap() {
        let report = analyze(&sample("0x887A0005", -2005270523, "0x1234"));
        assert_eq!(cause_ids(&report), vec!["device-removed"]);
        let advice = report.causes[0].advice;
        assert!(!advice.cause.to_ascii_lowercase().contains("512 mib"));
        assert!(
            !advice
                .steps
                .iter()
                .any(|step| step.contains("nv-profile --mb"))
        );
        assert!(
            advice
                .steps
                .iter()
                .any(|step| step.contains("LARP_D3D12_DRED=1"))
        );
        assert!(advice.cause.contains("generic"));
    }

    #[test]
    fn confirmed_heap_pressure_selects_the_shader_heap_advice() {
        let report = analyze(&loaded(&[
            (
                "logs/play.log",
                &play(
                    -2005270523,
                    "larp: host GPU failure: host GPU device removed after 1 submissions; no list was in flight and no page fault: the device was removed outside our command lists (on NVIDIA check the shader heap: larp.exe nv-profile)",
                ),
            ),
            (
                "data/7952987A/crashes.log",
                &crash("0x887A0005", "0x1234"),
            ),
        ]));
        assert!(report.signals.heap_capacity);
        assert_eq!(cause_ids(&report), vec!["device-removed-heap"]);
        let advice = report.causes[0].advice;
        assert!(advice.cause.contains("512 MiB"));
        assert!(
            advice
                .steps
                .iter()
                .any(|step| step.contains("nv-profile --mb 2048"))
        );
    }

    #[test]
    fn breakpoint_without_a_known_offset_gets_the_general_entry() {
        for offset in ["0x1111111", "0x2279daa", "0x4da6315"] {
            let report = analyze(&sample("0x80000003", -2147483645, offset));
            assert_eq!(
                cause_ids(&report),
                vec!["breakpoint"],
                "{offset}: {:?}",
                cause_ids(&report)
            );
            assert!(
                report.causes[0].advice.cause.contains("unmapped breakpoint"),
                "{offset}: {}",
                report.causes[0].advice.cause
            );
        }
    }

    #[test]
    fn a_mapped_breakpoint_with_device_removed_has_one_primary_cause() {
        let report = analyze(&loaded(&[
            (
                "logs/play.log",
                &play(
                    -2147483645,
                    "2026-12-06T12:00:01.000000Z ERROR larp_gpu::host: host GPU: submission failed; device removed: 0x887A0005",
                ),
            ),
            (
                "data/7952987A/crashes.log",
                &crash("0x80000003", "0x247af2d"),
            ),
        ]));
        let ids = cause_ids(&report);
        assert_eq!(ids.first().copied(), Some("resolution-breakpoint"), "{ids:?}");
        assert!(ids.contains(&"device-removed"), "{ids:?}");
        assert!(!ids.contains(&"breakpoint"), "{ids:?}");
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert_eq!(report.causes[1].confidence, "low");

        let markdown = render_markdown(&report);
        assert_eq!(markdown.matches("### Primary cause:").count(), 1, "{markdown}");
        assert!(
            markdown.contains("### Other signals in these logs"),
            "{markdown}"
        );
        assert!(!markdown.contains("### Likely cause"), "{markdown}");
        assert!(!markdown.contains("Unmapped breakpoint"), "{markdown}");

        let json = render_json(&report);
        assert!(json.contains("\"role\": \"primary\""), "{json}");
        assert!(json.contains("\"role\": \"other\""), "{json}");
    }

    #[test]
    fn shader_replace_cache_and_dxr_messages_are_recognised() {
        let shader = analyze(&loaded(&[(
            "logs/play.log",
            &play(
                -1,
                "Error: no replacement shaders: none of these folders exists",
            ),
        )]));
        assert!(cause_ids(&shader).contains(&"shader-replace"));
        assert_eq!(
            cause_ids(&shader).first().copied(),
            Some("shader-replace"),
            "{:?}",
            cause_ids(&shader)
        );
        assert!(
            shader.causes[0]
                .advice
                .steps
                .iter()
                .any(|step| step.contains("shader-replace"))
        );

        let cache = analyze(&loaded(&[(
            "logs/play.log",
            &play(
                -1,
                "WARN larp_gpu::shader_cache: shader cache: cannot be opened, every shader is translated afresh",
            ),
        )]));
        assert!(
            cause_ids(&cache).contains(&"cache"),
            "{:?}",
            cause_ids(&cache)
        );

        let dxr = analyze(&loaded(&[(
            "logs/play.log",
            &play(
                -1,
                "WARN larp_gpu::rt: host ray tracing: needs tier 1.1 (inline ray queries, the tier-1.1 vertex formats)",
            ),
        )]));
        assert!(cause_ids(&dxr).contains(&"dxr"), "{:?}", cause_ids(&dxr));
    }

    #[test]
    fn reads_a_store_zip_with_utf16_entries() {
        let dir = scratch("zip");
        let zip = dir.join("larp-logs-123.zip");
        let play_text = play(-1073741819, "");
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(play_text.encode_utf16().flat_map(u16::to_le_bytes));
        let entries = vec![
            ("logs/play.log".to_owned(), utf16),
            (
                "data/7952987A/crashes.log".to_owned(),
                crash("0xC0000005", "0x1234").into_bytes(),
            ),
            (
                "data/7952987A/settings.ini".to_owned(),
                b"[menu]\nconsole = series-s\n[controls]\nprofile = custom\n".to_vec(),
            ),
            (
                "options.ini".to_owned(),
                b"stream_budget = 2500\nresolution = 2560x1440\n".to_vec(),
            ),
        ];
        crate::ziplogs::write_zip(&zip, &entries).expect("a ZIP written");
        let loaded = load_input(&zip).expect("the ZIP read");
        let report = analyze(&loaded);
        assert_eq!(loaded.input, "zip");
        assert!(report.files.iter().any(|name| name == "logs/play.log"));
        // `play.log` states the console that actually ran; the INI only fills
        // what the log does not say.
        assert_eq!(report.console.as_deref(), Some("Xbox Series X"));
        assert_eq!(report.profile.as_deref(), Some("custom"));
        assert!(
            report
                .settings
                .iter()
                .any(|setting| setting == "stream_budget 2500")
        );
        assert!(
            report
                .settings
                .iter()
                .any(|setting| setting == "resolution 2560x1440")
        );
        assert!(cause_ids(&report).contains(&"access-violation"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_and_a_single_log_are_read() {
        let dir = scratch("folder");
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::create_dir_all(dir.join("data/7952987A")).unwrap();
        std::fs::write(dir.join("logs/play.log"), play(-2005270523, "")).unwrap();
        std::fs::write(
            dir.join("data/7952987A/crashes.log"),
            crash("0x887A0005", "0x1234"),
        )
        .unwrap();
        std::fs::write(
            dir.join("data/7952987A/settings.ini"),
            "[controls]\nprofile = custom\n",
        )
        .unwrap();
        let report = analyze(&load_input(&dir).expect("the folder read"));
        assert_eq!(report.console.as_deref(), Some("Xbox Series X"));
        assert!(report.profile.as_deref() == Some("custom"));
        assert!(cause_ids(&report).contains(&"device-removed"));

        let report =
            analyze(&load_input(&dir.join("data/7952987A/crashes.log")).expect("the log read"));
        assert!(cause_ids(&report).contains(&"device-removed"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fingerprint_ignores_timestamps_and_paths_but_sees_the_offset() {
        let a = format!(
            "{}\nunix time 100, process 1\nC:\\Users\\alice\\Larp\\bin\\larp.exe\n",
            crash("0xC0000005", "0x3e42541")
        );
        let b = format!(
            "{}\nunix time 999, process 2\nC:\\Users\\bob\\Downloads\\Larp\\bin\\larp.exe\n",
            crash("0xC0000005", "0x3e42541")
        );
        let a = analyze(&loaded(&[
            ("logs/play.log", &play(-1073741819, "")),
            ("crashes.log", &a),
        ]));
        let b = analyze(&loaded(&[
            ("logs/play.log", &play(-1073741819, "")),
            ("crashes.log", &b),
        ]));
        assert_eq!(a.fingerprint, b.fingerprint);
        let fingerprint = a.fingerprint.as_deref().expect("a crash fingerprint");
        assert_eq!(fingerprint.len(), 16);

        let c = analyze(&sample("0xC0000005", -1073741819, "0x3e42542"));
        assert_ne!(a.fingerprint, c.fingerprint);
    }

    #[test]
    fn redaction_covers_windows_and_home_paths() {
        let redacted = redact(
            r"C:\Users\alice\AppData\Local\larp /home/bob/larp C:/Users/carol/x D:\Users\dave\y",
        );
        assert!(!redacted.contains("alice"));
        assert!(!redacted.contains("bob"));
        assert!(!redacted.contains("carol"));
        assert!(!redacted.contains("dave"));
        assert!(redacted.contains(r"C:\Users\<user>\AppData"));
        assert!(redacted.contains("/home/<user>/larp"));
        assert!(redacted.contains("C:/Users/<user>/x"));
    }

    #[test]
    fn missing_information_is_listed() {
        let empty = analyze(&Loaded::new("file"));
        assert!(
            empty
                .missing
                .iter()
                .any(|item| item.contains("No larp logs found"))
        );
        assert!(empty.fingerprint.is_none());

        let settings = analyze(&loaded(&[("settings.ini", "[menu]\nconsole = series-x\n")]));
        assert!(
            settings
                .missing
                .iter()
                .any(|item| item.contains("No larp logs found"))
        );
        assert!(settings.missing.iter().any(|item| item.contains("No GPU")));
        assert!(
            settings
                .missing
                .iter()
                .any(|item| item.contains("No exit code"))
        );

        let full = analyze(&sample("0x887A0005", -2005270523, "0x1234"));
        assert!(
            full.missing
                .iter()
                .any(|item| item.contains("No `settings.ini`"))
        );
        assert!(full.missing.iter().any(|item| item.contains("CPU/RAM/OS")));
    }

    #[test]
    fn only_unknown_logs_are_not_crash_sources() {
        let dir = scratch("unknown-logs");
        std::fs::write(
            dir.join("leonida.log"),
            "setting = value\nexit code: -1073741819\nbuild 9.9.9 (deadbeefdeadbeef)\n",
        )
        .unwrap();
        std::fs::write(dir.join("supervisor.log"), "larp: unhandled exception 0xC0000005\n")
            .unwrap();
        let report = analyze(&load_input(&dir).expect("the folder read"));
        assert!(report.files.is_empty(), "{:?}", report.files);
        assert_eq!(report.signature, "no crash signature");
        assert!(report.fingerprint.is_none());
        assert!(
            report
                .missing
                .iter()
                .any(|item| item.contains("No larp logs found"))
        );
        let markdown = render_markdown(&report);
        assert!(markdown.contains("No larp logs found"));
        assert!(!markdown.lines().any(|line| line.starts_with("fingerprint ")));
        assert!(!markdown.contains("- **Signature:**"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_crashes_log_has_no_fingerprint() {
        let report = analyze(&loaded(&[("data/7952987A/crashes.log", "")]));
        assert!(report.fingerprint.is_none());
        assert!(!report.crash_evidence);
        assert_eq!(report.signature, "no crash signature");
        assert!(
            report
                .missing
                .iter()
                .any(|item| item.contains("No larp logs found"))
        );
        let markdown = render_markdown(&report);
        assert!(!markdown.lines().any(|line| line.starts_with("fingerprint ")));
        assert!(markdown.contains("No crash evidence found"));
        let json = render_json(&report);
        assert!(json.contains("\"fingerprint\": null"));
        assert!(json.contains("\"evidence\": false"));
    }

    #[test]
    fn a_real_play_log_still_produces_a_crash_report() {
        let report = analyze(&loaded(&[
            ("logs/play.log", &play(-2005270523, "")),
            (
                "data/7952987A/crashes.log",
                &crash("0x887A0005", "0x19f4f58"),
            ),
        ]));
        assert!(report.crash_evidence);
        assert_eq!(
            report.fingerprint.as_deref().map(str::len),
            Some(16),
            "{:?}",
            report.fingerprint
        );
        assert!(cause_ids(&report).contains(&"device-removed"));
        assert!(report.signature.contains("0x887A0005"));
        assert!(report.signature.contains("-2005270523"));
    }

    #[test]
    fn launcher_and_profile_come_from_the_log_name() {
        let report = analyze(&loaded(&[(
            "logs/larp-seriesx-kbm-20251206-120000.log",
            &play(-1, ""),
        )]));
        assert_eq!(
            report.launcher.as_deref(),
            Some("Series X, keyboard & mouse")
        );
        assert_eq!(report.profile.as_deref(), Some("series-x-kbm"));
    }

    #[test]
    fn ansi_adapter_line_keeps_the_full_gpu_model_and_context() {
        let ansi = "\x1b[2m2026-12-06T21:47:04.765246Z\x1b[0m \x1b[32m INFO\x1b[0m \
                    \x1b[2mlarp_gpu::host\x1b[0m\x1b[2m:\x1b[0m host device: selected \
                    high-performance adapter \x1b[3madapter\x1b[0m\x1b[2m=\x1b[0mNVIDIA GeForce \
                    RTX 4060 Laptop GPU \x1b[3mvendor\x1b[0m\x1b[2m=\x1b[0m0x10de \
                    \x1b[3mvram_mb\x1b[0m\x1b[2m=\x1b[0m7956";
        let settings = "settings       C:\\Games\\CNF-Larp\\Larp\\data\\7952987A\\settings.ini: \
                        19 of 103 options set: upscaler=dlss, upscaler_mode=quality, \
                        frame_generation=4x, frame_generator=dlss, reflex=boost, sync_interval=2, \
                        desired_fps=60";
        let text = format!(
            "build          Xbox Series master (b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93)\n\
             console        Xbox Series S\n\
             {ansi}\n\
             {settings}\n"
        );
        let report = analyze(&loaded(&[("logs/play.log", &text)]));
        assert_eq!(
            report.gpu_device.as_deref(),
            Some("NVIDIA GeForce RTX 4060 Laptop GPU")
        );
        assert_eq!(report.gpu_vendor.as_deref(), Some("NVIDIA"));
        assert_eq!(report.gpu_vram_mb, Some(7956));
        assert!(
            report
                .settings
                .iter()
                .any(|setting| setting == "upscaler dlss")
        );
        assert!(
            report
                .settings
                .iter()
                .any(|setting| setting == "frame_generation 4x")
        );
        assert!(
            report
                .settings
                .iter()
                .any(|setting| setting == "sync_interval 2")
        );

        // A settings/GPU line alone is still not crash evidence.
        assert!(!report.crash_evidence);
        assert!(report.fingerprint.is_none());

        let markdown = render_markdown(&report);
        assert!(
            markdown.contains("NVIDIA GeForce RTX 4060 Laptop GPU (7956 MB)"),
            "{markdown}"
        );
        assert!(!markdown.contains("NVIDIA (NVIDIA"));
        assert!(!markdown.lines().any(|line| line.starts_with("fingerprint ")));
    }

    #[test]
    fn markdown_and_json_carry_the_fingerprint() {
        let report = analyze(&sample("0x887A0005", -2005270523, "0x1234"));
        let fingerprint = report.fingerprint.as_deref().expect("a crash fingerprint");
        let markdown = render_markdown(&report);
        assert!(markdown.contains(&format!("fingerprint {fingerprint}")));
        assert!(markdown.contains("Primary cause"));
        assert!(markdown.contains("Troubleshooting"));
        assert!(!markdown.contains("alice"));

        let json = render_json(&report);
        assert!(json.starts_with('{'));
        assert!(json.ends_with("}\n"));
        assert!(json.contains(&format!("\"fingerprint\": \"{fingerprint}\"")));
        assert!(json.contains("\"device_removed\": false"));
        assert!(json.contains("\"schema\": 1"));
    }
}
