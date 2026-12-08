//! Windowless game launcher, live log tailing, error diagnostics, native
//! Win32 folder picker, and silent `larp.exe` tool runner.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};

use crate::paths::{LarpPaths, decode_text};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Win32 process creation flag that suppresses console windows completely.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Console hardware profile passed to `launch.ps1` / `larp.exe --console`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleProfile {
    SeriesS,
    SeriesX,
}

impl ConsoleProfile {
    /// CLI argument value (`series-s` or `series-x`).
    pub fn as_arg(self) -> &'static str {
        match self {
            Self::SeriesS => "series-s",
            Self::SeriesX => "series-x",
        }
    }

    /// Display label for the launcher UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::SeriesS => "Xbox Series S",
            Self::SeriesX => "Xbox Series X",
        }
    }
}

/// Structured error report surfaced when a launch exits with a non-zero code.
#[derive(Clone, Debug)]
pub struct LaunchError {
    pub exit_code: i32,
    pub hex_code: String,
    pub error_lines: Vec<String>,
    pub hint: Option<String>,
    pub err_log_path: PathBuf,
}

/// High-level lifecycle state of the active or most recent game launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchPhase {
    Idle,
    Launching,
    LoadingImage,
    CompilingShaders(String),
    Running,
    FinishedOk,
    Failed,
}

/// Thread-safe UI snapshot polled by the frontend each frame.
#[derive(Clone, Debug)]
pub struct LaunchSnapshot {
    pub phase: LaunchPhase,
    pub running: bool,
    pub elapsed_secs: f32,
    pub status_line: String,
    pub recent_lines: Vec<String>,
    pub last_error: Option<LaunchError>,
}

struct LaunchState {
    phase: LaunchPhase,
    running: bool,
    child_pid: Option<u32>,
    stop_requested: bool,
    started_at: Option<Instant>,
    finished_elapsed: f32,
    status_line: String,
    recent_lines: VecDeque<String>,
    last_error: Option<LaunchError>,
}

impl LaunchState {
    fn new() -> Self {
        Self {
            phase: LaunchPhase::Idle,
            running: false,
            child_pid: None,
            stop_requested: false,
            started_at: None,
            finished_elapsed: 0.0,
            status_line: "Ready to launch".to_owned(),
            recent_lines: VecDeque::with_capacity(64),
            last_error: None,
        }
    }

    fn push_line(&mut self, line: String) {
        const MAX_LINES: usize = 60;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(next_phase) = classify_phase_line(trimmed, &self.phase) {
            self.phase = next_phase;
        }
        self.status_line = trimmed.to_owned();
        if self.recent_lines.len() >= MAX_LINES {
            self.recent_lines.pop_front();
        }
        self.recent_lines.push_back(trimmed.to_owned());
    }
}

/// Manages asynchronous windowless game launches and live status tailing.
pub struct LaunchController {
    state: Arc<Mutex<LaunchState>>,
}

impl Default for LaunchController {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LaunchCommandPlan {
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(&'static str, String)>,
    working_dir: PathBuf,
    /// When `true`, `LarpLauncher` writes stdout/stderr directly to `logs/play.log`
    /// and `logs/play.log.err` (used when `bin/launch.ps1` is absent).
    direct_log_capture: bool,
}

fn build_launch_plan(
    paths: &LarpPaths,
    profile: ConsoleProfile,
    skip_intro: bool,
    frame_rate: Option<u32>,
    stream_budget: Option<u32>,
) -> Result<LaunchCommandPlan> {
    if paths.launch_ps1.is_file() {
        let mut args = vec![
            "-NoProfile".to_owned(),
            "-NonInteractive".to_owned(),
            "-ExecutionPolicy".to_owned(),
            "Bypass".to_owned(),
            "-File".to_owned(),
            paths.launch_ps1.to_string_lossy().into_owned(),
        ];

        if profile == ConsoleProfile::SeriesS {
            args.push("-SeriesS".to_owned());
        }
        if !skip_intro {
            args.push("-Intro".to_owned());
        }

        return Ok(LaunchCommandPlan {
            program: PathBuf::from("powershell.exe"),
            args,
            env: Vec::new(),
            working_dir: paths.root.clone(),
            direct_log_capture: false,
        });
    }

    // Direct `bin\larp.exe` fallback when `bin\launch.ps1` is absent.
    if !paths.larp_exe.is_file() {
        bail!(
            "Neither {} nor {} exists. Place LarpLauncher.exe in your Larp\\ root folder.",
            paths.launch_ps1.display(),
            paths.larp_exe.display()
        );
    }
    let game_dir = paths.read_game_dir().ok_or_else(|| {
        anyhow!(
            "Game folder is not configured ({} is missing or empty).",
            paths.game_dir_txt.display()
        )
    })?;
    let game_exe = game_dir.join("game_scarlett_master.exe");
    if !game_exe.is_file() {
        bail!(
            "game_scarlett_master.exe was not found in {}",
            game_dir.display()
        );
    }

    let mut args = vec![
        "run".to_owned(),
        game_exe.to_string_lossy().into_owned(),
        "--execute".to_owned(),
        "--console".to_owned(),
        profile.as_arg().to_owned(),
    ];
    if let Some(mb) = stream_budget {
        args.push("--stream-budget".to_owned());
        args.push(mb.to_string());
    }
    if skip_intro {
        args.push("--".to_owned());
        args.push("-skipToIIS".to_owned());
    }

    let mut env = vec![
        (
            "LARP_CACHE_DIR",
            paths.cache_dir.to_string_lossy().into_owned(),
        ),
        (
            "LARP_DATA_DIR",
            paths.data_dir.to_string_lossy().into_owned(),
        ),
        ("LARP_SKIP_INTRO", if skip_intro { "1" } else { "0" }.to_owned()),
    ];
    let dlss_dir = paths.bin_dir.join("dlss");
    if dlss_dir.is_dir() {
        env.push(("LARP_DLSS_PATH", dlss_dir.to_string_lossy().into_owned()));
    }
    let fsr_dir = paths.bin_dir.join("fsr");
    if fsr_dir.is_dir() {
        env.push(("LARP_FSR_PATH", fsr_dir.to_string_lossy().into_owned()));
    }
    let replace_dir = paths.bin_dir.join("shader-replace");
    if replace_dir.is_dir() {
        env.push((
            "LARP_SHADER_REPLACE",
            replace_dir.to_string_lossy().into_owned(),
        ));
    }
    let controls_ini = paths.root.join("controls.ini");
    if controls_ini.is_file() {
        env.push((
            "LARP_CONTROLS_INI",
            controls_ini.to_string_lossy().into_owned(),
        ));
    }
    if let Some(fps) = frame_rate {
        env.push(("LARP_FRAME_RATE", fps.to_string()));
    }

    Ok(LaunchCommandPlan {
        program: paths.larp_exe.clone(),
        args,
        env,
        working_dir: paths.root.clone(),
        direct_log_capture: true,
    })
}

fn classify_phase_line(line: &str, current: &LaunchPhase) -> Option<LaunchPhase> {
    let lc = line.to_ascii_lowercase();
    if lc.contains("every queued one is made") || lc.contains("first settings apply") || lc.contains("swapchain") || lc.contains("created window")
        || lc.contains("title gets its input")
        || lc.contains("first frame presented")
    {
        return Some(LaunchPhase::Running);
    }
    if lc.contains("pipelines:") || lc.contains("compiling") || lc.contains("prewarming") {
        if *current == LaunchPhase::Running {
            return None;
        }
        return Some(LaunchPhase::CompilingShaders(line.to_owned()));
    }
    if matches!(current, LaunchPhase::Idle | LaunchPhase::Launching)
        && (lc.contains("loading")
            || lc.contains("mapping")
            || lc.contains("d3d12")
            || lc.contains("host device")
            || lc.contains("game_scarlett_master"))
    {
        return Some(LaunchPhase::LoadingImage);
    }
    None
}

/// Returns a targeted diagnostic hint for known LarpCity exit codes and log errors.
pub(crate) fn diagnostic_hint(exit_code: i32, error_lines: &[String]) -> Option<String> {
    let joined = error_lines.join("\n").to_ascii_lowercase();
    if joined.contains("no replacement shaders") {
        return Some(
            "Missing bin\\shader-replace\\ folder. Place LarpLauncher.exe inside the full Larp\\ runtime package next to bin\\shader-replace\\."
                .to_owned(),
        );
    }
    if joined.contains("game-dir.txt") || joined.contains("game_scarlett_master.exe") {
        return Some(
            "Game folder is not configured or missing game_scarlett_master.exe. Use Browse Folder to select your unpacked game dump."
                .to_owned(),
        );
    }
    if joined.contains("options.ini") && joined.contains("not an option") {
        return Some(
            "options.ini contains an unsupported key or value. Reset Engine & Streaming settings to safe defaults and try again."
                .to_owned(),
        );
    }

    match exit_code {
        -2005270523 => Some(
            "DXGI_ERROR_DEVICE_REMOVED (0x887A0005): On NVIDIA GPUs, set the driver shader heap to 2048 MB (or 1024 MB on 8-10 GB cards) via Admin PowerShell: `bin\\larp.exe nv-profile --mb 2048`. On 8-12 GB cards, also use Series S and set stream_budget = 2500."
                .to_owned(),
        ),
        -2005270522 => Some(
            "DXGI_ERROR_DEVICE_HUNG (0x887A0006): GPU driver reset or hang. Try Series S, lower stream_budget in Engine & Streaming, check NVIDIA shader heap (nv-profile), or rebuild the shader cache."
                .to_owned(),
        ),
        -1073740791 => Some(
            "Intentional abort (0xC0000409, often WaterTarget: no host copy): Force bin\\larp.exe to High Performance GPU in Windows Graphics Settings (fixes laptops/iGPUs), use Series S, set stream_budget = 2000-2500, and ensure your Windows SSD pagefile is enabled."
                .to_owned(),
        ),
        -1073741819 => Some(
            "Access violation (0xC0000005): On AMD Radeon GPUs (amdxc64.dll during shader compilation), update to the latest AMD build and run Rebuild All Shaders. Otherwise inspect data\\7952987A\\crashes.log."
                .to_owned(),
        ),
        -2147483645 => Some(
            "Engine assertion / breakpoint (0x80000003): Check data\\7952987A\\crashes.log for the +0x offset (+0x3e42541 = missing data\\ttdb\\graphics\\ttdb_graphics.ttpf; +0x2219650 = Series S with upscaler_mode=native; +0x247af2d = unsupported resolution)."
                .to_owned(),
        ),
        78 => Some(
            "Unsupported GPU (exit 78): Host GPU lacks DirectX Ray Tracing (DXR tier 0.0). A DXR-capable GPU is required."
                .to_owned(),
        ),
        _ => None,
    }
}

/// Extracts exact non-empty diagnostic error lines from `logs/play.log.err`,
/// falling back to captured stderr lines or relevant tail lines from `logs/play.log`.
pub(crate) fn strip_ansi_codes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                let _ = chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn collect_error_lines(
    err_log_path: &Path,
    play_log_path: &Path,
    captured_stderr: &[String],
) -> Vec<String> {
    const MAX_ERR_LINES: usize = 40;

    if let Ok(bytes) = std::fs::read(err_log_path) {
        let text = decode_text(&bytes);
        let lines: Vec<String> = text
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .map(strip_ansi_codes)
            .collect();
        if !lines.is_empty() {
            let start = lines.len().saturating_sub(MAX_ERR_LINES);
            return lines[start..].to_vec();
        }
    }

    let stderr_clean: Vec<String> = captured_stderr
        .iter()
        .map(|l| l.trim_end())
        .filter(|l| !l.trim().is_empty())
        .map(strip_ansi_codes)
        .collect();
    if !stderr_clean.is_empty() {
        let start = stderr_clean.len().saturating_sub(MAX_ERR_LINES);
        return stderr_clean[start..].to_vec();
    }

    let tail = read_log_tail(play_log_path, 40);
    let highlighted: Vec<String> = tail
        .lines()
        .filter(|l| {
            let lc = l.to_ascii_lowercase();
            lc.contains("error")
                || lc.contains("panic")
                || lc.contains("fatal")
                || lc.contains("stopping")
                || lc.contains("failed")
                || lc.contains("unsupported gpu")
                || lc.contains("device removed")
                || lc.contains("exception")
        })
        .map(strip_ansi_codes)
        .collect();
    if !highlighted.is_empty() {
        return highlighted;
    }

    tail.lines()
        .rev()
        .take(15)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(strip_ansi_codes)
        .collect()
}

fn poll_log_file(path: &Path, offset: &mut u64, partial: &mut String, out: &mut Vec<String>) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return;
    };
    if len < *offset {
        // Log file was truncated for a new launch.
        *offset = 0;
        partial.clear();
    }
    if len == *offset {
        return;
    }
    if file.seek(SeekFrom::Start(*offset)).is_err() {
        return;
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return;
    }
    *offset += buf.len() as u64;
    let decoded = String::from_utf8_lossy(&buf);
    partial.push_str(&decoded);

    while let Some(nl) = partial.find('\n') {
        let line = partial[..nl].trim_end_matches('\r').to_owned();
        partial.drain(..=nl);
        if !line.trim().is_empty() {
            out.push(line);
        }
    }
}

impl LaunchController {
    /// Creates a new idle `LaunchController`.
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(LaunchState::new())),
        }
    }

    /// Returns a point-in-time snapshot of the launch state for UI rendering.
    pub fn snapshot(&self) -> LaunchSnapshot {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let elapsed_secs = if guard.running {
            guard
                .started_at
                .map(|t| t.elapsed().as_secs_f32())
                .unwrap_or(0.0)
        } else {
            guard.finished_elapsed
        };
        LaunchSnapshot {
            phase: guard.phase.clone(),
            running: guard.running,
            elapsed_secs,
            status_line: guard.status_line.clone(),
            recent_lines: guard.recent_lines.iter().cloned().collect(),
            last_error: guard.last_error.clone(),
        }
    }

    /// Dismisses any stored launch error and returns failed state to idle.
    pub fn clear_error(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.last_error = None;
        if guard.phase == LaunchPhase::Failed {
            guard.phase = LaunchPhase::Idle;
            guard.status_line = "Ready to launch".to_owned();
        }
    }

    /// Terminates the active game process tree (`powershell.exe` + `larp.exe`).
    pub fn stop(&self) {
        let pid = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.running {
                return;
            }
            guard.stop_requested = true;
            guard.status_line = "Stopping game process...".to_owned();
            guard.child_pid
        };
        if let Some(pid) = pid {
            #[cfg(windows)]
            {
                let mut kill_cmd = Command::new("taskkill");
                kill_cmd.args(["/F", "/T", "/PID", &pid.to_string()]);
                kill_cmd.creation_flags(CREATE_NO_WINDOW);
                let _ = kill_cmd.status();
            }
            #[cfg(not(windows))]
            {
                let _ = Command::new("kill").args(["-TERM", &pid.to_string()]).status();
            }
        }
    }

    /// Starts a windowless game launch on a background monitor thread.
    pub fn start(
        &self,
        paths: &LarpPaths,
        profile: ConsoleProfile,
        skip_intro: bool,
        frame_rate: Option<u32>,
        stream_budget: Option<u32>,
    ) -> Result<()> {
        {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.running {
                bail!("A LarpCity session is already running.");
            }
        }

        let plan = build_launch_plan(paths, profile, skip_intro, frame_rate, stream_budget)?;
        let _ = std::fs::create_dir_all(&paths.logs_dir);
        if plan.direct_log_capture {
            let _ = std::fs::create_dir_all(&paths.cache_dir);
            let _ = std::fs::create_dir_all(&paths.data_dir);
        }

        let play_log_path = paths.logs_dir.join("play.log");
        let err_log_path = paths.logs_dir.join("play.log.err");
        let initial_log_offset = if plan.direct_log_capture {
            0
        } else {
            std::fs::metadata(&play_log_path).map(|m| m.len()).unwrap_or(0)
        };

        let mut cmd = Command::new(&plan.program);
        cmd.args(&plan.args)
            .current_dir(&plan.working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in &plan.env {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().with_context(|| {
            format!("failed to start launcher process {}", plan.program.display())
        })?;

        let started_at = Instant::now();
        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.phase = LaunchPhase::Launching;
            guard.running = true;
            guard.child_pid = Some(child.id());
            guard.stop_requested = false;
            guard.started_at = Some(started_at);
            guard.finished_elapsed = 0.0;
            guard.status_line = format!("Launching {}...", profile.label());
            guard.recent_lines.clear();
            guard.last_error = None;
        }

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let state = Arc::clone(&self.state);
        let direct_capture = plan.direct_log_capture;

        std::thread::Builder::new()
            .name("larp-launch-monitor".into())
            .spawn(move || {
                let captured_stderr: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

                let stdout_handle = stdout.map(|pipe| {
                    let st = Arc::clone(&state);
                    let log_file = if direct_capture {
                        File::create(&play_log_path).ok()
                    } else {
                        None
                    };
                    std::thread::Builder::new()
                        .name("larp-stdout".into())
                        .spawn(move || {
                            let mut log_file = log_file;
                            let mut reader = BufReader::new(pipe);
                            let mut raw = Vec::new();
                            while reader.read_until(b'\n', &mut raw).unwrap_or(0) > 0 {
                                if let Some(ref mut f) = log_file {
                                    let _ = f.write_all(&raw);
                                }
                                let line = String::from_utf8_lossy(&raw)
                                    .trim_end_matches(['\r', '\n'])
                                    .to_owned();
                                raw.clear();
                                if !line.trim().is_empty() {
                                    let mut guard = st.lock().unwrap_or_else(|e| e.into_inner());
                                    guard.push_line(line);
                                }
                            }
                        })
                        .ok()
                });

                let stderr_handle = stderr.map(|pipe| {
                    let st = Arc::clone(&state);
                    let err_buf = Arc::clone(&captured_stderr);
                    let err_file = if direct_capture {
                        File::create(&err_log_path).ok()
                    } else {
                        None
                    };
                    std::thread::Builder::new()
                        .name("larp-stderr".into())
                        .spawn(move || {
                            let mut err_file = err_file;
                            let mut reader = BufReader::new(pipe);
                            let mut raw = Vec::new();
                            while reader.read_until(b'\n', &mut raw).unwrap_or(0) > 0 {
                                if let Some(ref mut f) = err_file {
                                    let _ = f.write_all(&raw);
                                }
                                let line = String::from_utf8_lossy(&raw)
                                    .trim_end_matches(['\r', '\n'])
                                    .to_owned();
                                raw.clear();
                                if !line.trim().is_empty() {
                                    {
                                        let mut eb =
                                            err_buf.lock().unwrap_or_else(|e| e.into_inner());
                                        eb.push(line.clone());
                                    }
                                    let mut guard = st.lock().unwrap_or_else(|e| e.into_inner());
                                    guard.push_line(line);
                                }
                            }
                        })
                        .ok()
                });

                let mut log_offset = initial_log_offset;
                let mut partial = String::new();
                let mut new_lines = Vec::new();

                let exit_status = loop {
                    if !direct_capture {
                        new_lines.clear();
                        poll_log_file(&play_log_path, &mut log_offset, &mut partial, &mut new_lines);
                        if !new_lines.is_empty() {
                            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                            for line in new_lines.drain(..) {
                                guard.push_line(line);
                            }
                        }
                    }

                    match child.try_wait() {
                        Ok(Some(status)) => break Ok(status),
                        Ok(None) => std::thread::sleep(Duration::from_millis(120)),
                        Err(e) => break Err(e),
                    }
                };

                if let Some(Some(h)) = stdout_handle {
                    let _ = h.join();
                }
                if let Some(Some(h)) = stderr_handle {
                    let _ = h.join();
                }

                // Final log drain after process exit.
                if !direct_capture {
                    new_lines.clear();
                    poll_log_file(&play_log_path, &mut log_offset, &mut partial, &mut new_lines);
                    if !partial.trim().is_empty() {
                        new_lines.push(std::mem::take(&mut partial));
                    }
                    if !new_lines.is_empty() {
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        for line in new_lines.drain(..) {
                            guard.push_line(line);
                        }
                    }
                }

                let elapsed = started_at.elapsed().as_secs_f32();
                match exit_status {
                    Ok(status) if status.success() => {
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.running = false;
                        guard.child_pid = None;
                        guard.finished_elapsed = elapsed;
                        guard.phase = LaunchPhase::FinishedOk;
                        guard.status_line = "Session exited cleanly.".to_owned();
                    }
                    Ok(_) if state.lock().unwrap_or_else(|e| e.into_inner()).stop_requested => {
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.running = false;
                        guard.child_pid = None;
                        guard.stop_requested = false;
                        guard.finished_elapsed = elapsed;
                        guard.phase = LaunchPhase::Idle;
                        guard.status_line = "Stopped by user.".to_owned();
                    }
                    Ok(status) => {
                        let code = status.code().unwrap_or(-1);
                        let hex_code = format!("0x{:08X}", code as u32);
                        let stderr_lines = captured_stderr
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        let error_lines =
                            collect_error_lines(&err_log_path, &play_log_path, &stderr_lines);
                        let hint = diagnostic_hint(code, &error_lines);
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.running = false;
                        guard.child_pid = None;
                        guard.finished_elapsed = elapsed;
                        guard.phase = LaunchPhase::Failed;
                        guard.status_line = format!("Exited with code {code} ({hex_code})");
                        guard.last_error = Some(LaunchError {
                            exit_code: code,
                            hex_code,
                            error_lines,
                            hint,
                            err_log_path,
                        });
                    }
                    Err(e) => {
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.running = false;
                        guard.child_pid = None;
                        guard.finished_elapsed = elapsed;
                        guard.phase = LaunchPhase::Failed;
                        guard.status_line = format!("Failed to monitor process: {e}");
                        guard.last_error = Some(LaunchError {
                            exit_code: -1,
                            hex_code: "0xFFFFFFFF".to_owned(),
                            error_lines: vec![e.to_string()],
                            hint: None,
                            err_log_path,
                        });
                    }
                }
            })
            .context("failed to spawn launch monitor thread")?;

        Ok(())
    }
}

/// Reads up to the last `max_lines` lines of a log file without loading huge
/// logs entirely into memory.
pub fn read_log_tail(path: &Path, max_lines: usize) -> String {
    strip_ansi_codes(&read_log_tail_raw(path, max_lines))
}

fn read_log_tail_raw(path: &Path, max_lines: usize) -> String {
    const MAX_TAIL_BYTES: u64 = 256 * 1024;
    if max_lines == 0 {
        return String::new();
    }
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return String::new();
    };
    let truncated = len > MAX_TAIL_BYTES;
    if truncated && file.seek(SeekFrom::Start(len - MAX_TAIL_BYTES)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let text = decode_text(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    if truncated && lines.len() > 1 {
        // Drop potentially partial leading line after byte seek.
        lines.remove(0);
    }
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

/// Opens `dir` in Windows File Explorer.
#[cfg(windows)]
pub fn open_in_explorer(dir: &Path) -> Result<()> {
    let target = if dir.exists() {
        dir.to_path_buf()
    } else if let Some(parent) = dir.parent()
        && parent.exists()
    {
        parent.to_path_buf()
    } else {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("failed to create folder {}", dir.display()))?;
        dir.to_path_buf()
    };
    Command::new("explorer.exe")
        .arg(&target)
        .spawn()
        .with_context(|| format!("failed to open Explorer at {}", target.display()))?;
    Ok(())
}

#[cfg(not(windows))]
pub fn open_in_explorer(_dir: &Path) -> Result<()> {
    bail!("File Explorer is only available on Windows")
}

/// Opens the native Win32 folder picker (`IFileOpenDialog` with
/// `FOS_PICKFOLDERS`) on a dedicated STA helper thread.
#[cfg(windows)]
pub fn pick_game_folder(initial: Option<&Path>) -> Result<Option<PathBuf>> {
    let start = initial.map(Path::to_path_buf);
    let handle = std::thread::Builder::new()
        .name("larp-folder-picker".into())
        .spawn(move || pick_folder_com(start.as_deref()))
        .context("failed to spawn folder picker thread")?;
    match handle.join() {
        Ok(res) => res,
        Err(_) => bail!("folder picker dialog panicked"),
    }
}

#[cfg(windows)]
fn pick_folder_com(initial: Option<&Path>) -> Result<Option<PathBuf>> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
        IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::core::{HRESULT, PCWSTR, w};

    const ERROR_CANCELLED: u32 = 1223;

    // SAFETY: Dedicated helper thread; COM STA is initialized here and all COM
    // interfaces are dropped before `CoUninitialize`.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if init.is_err() {
            bail!("COM initialization failed ({init:?})");
        }
        let result = (|| -> windows::core::Result<Option<PathBuf>> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let options = dialog.GetOptions()?;
            dialog.SetOptions(
                options
                    | FOS_PICKFOLDERS
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_NOCHANGEDIR,
            )?;
            dialog.SetTitle(w!("Select Folder"))?;
            if let Some(dir) = initial
                && dir.is_dir()
            {
                let wide: Vec<u16> = dir
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                if let Ok(item) =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
                {
                    let _ = dialog.SetFolder(&item);
                }
            }
            if let Err(e) = dialog.Show(None) {
                if e.code() == HRESULT::from_win32(ERROR_CANCELLED) {
                    return Ok(None);
                }
                return Err(e);
            }
            let item = dialog.GetResult()?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(OsString::from_wide(name.as_wide()));
            CoTaskMemFree(Some(name.0 as *const core::ffi::c_void));
            Ok(Some(path))
        })();
        CoUninitialize();
        result.map_err(|e| anyhow!("folder picker failed: {e}"))
    }
}

#[cfg(not(windows))]
pub fn pick_game_folder(_initial: Option<&Path>) -> Result<Option<PathBuf>> {
    bail!("native folder picker is only available on Windows")
}

/// Runs a `larp.exe` CLI subcommand (such as `nv-profile` or `zip-logs`)
/// silently without spawning a console window and returns its combined output.
pub fn run_larp_tool_silent(larp_exe: &Path, root: &Path, args: &[&str]) -> Result<String> {
    if !larp_exe.is_file() {
        bail!("larp.exe not found at {}", larp_exe.display());
    }
    let mut cmd = Command::new(larp_exe);
    cmd.args(args)
        .current_dir(root)
        .env("LARP_CACHE_DIR", root.join("cache"))
        .env("LARP_DATA_DIR", root.join("data"))
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd
        .output()
        .with_context(|| format!("failed to run {}", larp_exe.display()))?;

    let stdout = decode_text(&output.stdout);
    let stderr = decode_text(&output.stderr);
    let mut combined = String::new();
    if !stdout.trim().is_empty() {
        combined.push_str(stdout.trim_end());
    }
    if !stderr.trim().is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(stderr.trim_end());
    }

    if output.status.success() {
        Ok(combined)
    } else {
        let code = output.status.code().unwrap_or(-1);
        if combined.is_empty() {
            bail!("larp.exe exited with code {code}");
        }
        bail!("larp.exe exited with code {code}:\n{combined}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-launcher-launch-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn builds_launch_ps1_plan_with_series_s_and_intro_switches() {
        let root = temp_root("ps1");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            bin.join("launch.ps1"),
            "param([switch]$Intro, [switch]$SeriesS)\n",
        )
        .unwrap();

        let paths = LarpPaths::from_root(root.clone());
        // Series X with skip_intro = true passes neither -SeriesS nor -Intro
        let plan = build_launch_plan(&paths, ConsoleProfile::SeriesX, true, Some(60), Some(3000))
            .unwrap();
        assert_eq!(plan.program, PathBuf::from("powershell.exe"));
        assert!(plan.args.contains(&"-NoProfile".to_owned()));
        assert!(plan.args.contains(&"-NonInteractive".to_owned()));
        assert!(!plan.args.contains(&"-SeriesS".to_owned()));
        assert!(!plan.args.contains(&"-Intro".to_owned()));
        assert!(!plan.direct_log_capture);

        // Series S with skip_intro = false passes both -SeriesS and -Intro
        let plan2 = build_launch_plan(&paths, ConsoleProfile::SeriesS, false, None, None).unwrap();
        assert!(plan2.args.contains(&"-SeriesS".to_owned()));
        assert!(plan2.args.contains(&"-Intro".to_owned()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn builds_direct_larp_exe_fallback_plan_when_launch_ps1_is_absent() {
        let root = temp_root("direct");
        let bin = root.join("bin");
        let game = root.join("GameDump");
        std::fs::create_dir_all(bin.join("dlss")).unwrap();
        std::fs::create_dir_all(bin.join("fsr")).unwrap();
        std::fs::create_dir_all(bin.join("shader-replace")).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(bin.join("larp.exe"), b"").unwrap();
        std::fs::write(game.join("game_scarlett_master.exe"), b"").unwrap();
        std::fs::write(root.join("controls.ini"), b"").unwrap();

        let paths = LarpPaths::from_root(root.clone());
        paths.write_game_dir(&game).unwrap();

        let plan = build_launch_plan(&paths, ConsoleProfile::SeriesS, true, Some(40), Some(2500))
            .unwrap();
        assert_eq!(plan.program, bin.join("larp.exe"));
        assert!(plan.direct_log_capture);
        assert_eq!(plan.args[0], "run");
        assert!(plan.args.contains(&"--execute".to_owned()));
        assert!(plan.args.contains(&"--console".to_owned()));
        assert!(plan.args.contains(&"series-s".to_owned()));
        assert!(plan.args.contains(&"--stream-budget".to_owned()));
        assert!(plan.args.contains(&"2500".to_owned()));
        assert!(plan.args.contains(&"-skipToIIS".to_owned()));
        assert!(plan.env.iter().any(|(k, v)| *k == "LARP_FRAME_RATE" && v == "40"));
        assert!(plan.env.iter().any(|(k, v)| *k == "LARP_SKIP_INTRO" && v == "1"));
        assert!(plan.env.iter().any(|(k, _)| *k == "LARP_DLSS_PATH"));
        assert!(plan.env.iter().any(|(k, _)| *k == "LARP_FSR_PATH"));
        assert!(plan.env.iter().any(|(k, _)| *k == "LARP_SHADER_REPLACE"));
        assert!(plan.env.iter().any(|(k, _)| *k == "LARP_CONTROLS_INI"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_error_logs_and_matches_known_exit_code_hints() {
        let root = temp_root("errlog");
        let err_log = root.join("play.log.err");
        let play_log = root.join("play.log");
        std::fs::write(
            &err_log,
            "\nError: D3D12 device removed (0x887A0005)\n  reason: DXGI_ERROR_DEVICE_REMOVED\n",
        )
        .unwrap();

        let lines = collect_error_lines(&err_log, &play_log, &[]);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("0x887A0005"));

        for code in [-2005270523, -1073740791, -1073741819, -2147483645, 78] {
            assert!(
                diagnostic_hint(code, &[]).is_some(),
                "expected hint for exit code {code}"
            );
        }

        // Fallback to play.log when play.log.err is empty
        std::fs::write(&err_log, "").unwrap();
        std::fs::write(
            &play_log,
            "info: startup\nError: no replacement shaders: none of these folders exists\n",
        )
        .unwrap();
        let fallback_lines = collect_error_lines(&err_log, &play_log, &[]);
        assert_eq!(fallback_lines.len(), 1);
        assert!(fallback_lines[0].contains("no replacement shaders"));
        assert!(
            diagnostic_hint(1, &fallback_lines)
                .unwrap()
                .contains("shader-replace")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_log_tail_limits_lines() {
        let root = temp_root("tail");
        let log = root.join("play.log");
        let content: String = (1..=50).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&log, content).unwrap();

        let tail = read_log_tail(&log, 5);
        assert_eq!(tail, "line 46\nline 47\nline 48\nline 49\nline 50");

        let _ = std::fs::remove_dir_all(&root);
    }
}
