use anyhow::{Context, Result, bail};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const CONFIG: &str = "crash-reporting.ini";
const MAX_LOG: usize = 32 * 1024;
const REPO: &str = "larpcity/larp";

fn enabled(root: &Path) -> bool {
    std::fs::read_to_string(root.join(CONFIG)).is_ok_and(|s| {
        s.lines().any(|line| {
            let line = line.split(['#', ';']).next().unwrap_or("").trim();
            line.split_once('=').is_some_and(|(k, v)| {
                k.trim() == "enabled" && v.trim().eq_ignore_ascii_case("true")
            })
        })
    })
}

fn package_root() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("locating larp.exe")?;
    let bin = exe.parent().context("locating the Larp bin directory")?;
    Ok(bin.parent().unwrap_or(bin).to_path_buf())
}

pub fn configure(enable: bool) -> Result<()> {
    let root = package_root()?;
    let path = root.join(CONFIG);
    std::fs::write(
        &path,
        if enable {
            "enabled = true\n"
        } else {
            "enabled = false\n"
        },
    )
    .with_context(|| format!("writing {}", path.display()))?;
    println!(
        "Automatic crash reporting {}: {}",
        if enable { "enabled" } else { "disabled" },
        path.display()
    );
    if enable {
        println!(
            "Only redacted crashes.log text is sent to a public GitHub issue after a later launch."
        );
    }
    Ok(())
}

fn redact(input: &str) -> String {
    let mut text = input.to_owned();
    for key in ["USERPROFILE", "HOME"] {
        if let Ok(home) = std::env::var(key) {
            if home.len() >= 3 {
                text = text.replace(&home, "<user-home>");
                text = text.replace(&home.replace('\\', "/"), "<user-home>");
                text = text.replace(&home.replace('/', "\\"), "<user-home>");
            }
        }
    }
    if let Ok(user) = std::env::var("USERNAME") {
        if user.len() >= 2 {
            for path in [
                format!("C:/Users/{user}"),
                format!("/home/{user}"),
                format!("/Users/{user}"),
            ] {
                text = text.replace(&path, "<user-home>");
            }
        }
    }
    text
}

fn tail(text: &str) -> &str {
    if text.len() <= MAX_LOG {
        return text;
    }
    let mut start = text.len() - MAX_LOG;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn read_log_tail(path: &Path) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file =
        std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let len = file.metadata()?.len();
    if len > MAX_LOG as u64 {
        file.seek(SeekFrom::Start(len - MAX_LOG as u64))?;
    }
    let mut bytes = Vec::with_capacity(len.min(MAX_LOG as u64) as usize);
    file.take(MAX_LOG as u64).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

struct TempReport(PathBuf);

impl Drop for TempReport {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn write_report_body(body: &str) -> Result<TempReport> {
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "larp-crash-report-{}-{nonce}.md",
        std::process::id()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .with_context(|| format!("creating temporary report {}", path.display()))?;
    let report = TempReport(path);
    let write_result = file.write_all(body.as_bytes());
    drop(file);
    write_result.context("writing temporary crash report")?;
    Ok(report)
}

fn gh(args: &[String]) -> Result<String> {
    let mut cmd = Command::new("gh");
    cmd.args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_HOST", "github.com")
        .env("GH_PAGER", "cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .context("starting GitHub CLI; install gh and sign in with gh auth login")?;
    let started = std::time::Instant::now();
    loop {
        if child.try_wait().context("checking GitHub CLI")?.is_some() {
            break;
        }
        if started.elapsed() >= std::time::Duration::from_secs(12) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("GitHub CLI exceeded the 12-second command budget");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let output = child
        .wait_with_output()
        .context("collecting GitHub CLI output")?;
    if !output.status.success() {
        bail!(
            "gh failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn submit(crash_log: &Path) -> Result<()> {
    let raw = read_log_tail(crash_log)?;
    if raw.is_empty() {
        return Ok(());
    }
    let log = tail(&redact(&raw)).to_owned();
    if log.trim().is_empty() {
        return Ok(());
    }
    let fingerprint = blake3::hash(log.as_bytes()).to_hex().to_string();
    let marker = crash_log.with_extension("reported");
    if std::fs::read_to_string(&marker).is_ok_and(|s| s.trim() == fingerprint) {
        return Ok(());
    }

    let title = format!("[Auto crash] {fingerprint}");
    let jq = format!(".[] | select(.title == \"{title}\") | .number");
    let existing = gh(&[
        "issue".into(),
        "list".into(),
        "--repo".into(),
        REPO.into(),
        "--state".into(),
        "open".into(),
        "--search".into(),
        fingerprint.clone(),
        "--json".into(),
        "number,title".into(),
        "--jq".into(),
        jq,
    ])
    .context("searching existing crash reports")?;

    let longest_fence = log
        .chars()
        .fold((0usize, 0usize), |(best, run), ch| {
            if ch == '~' {
                (best.max(run + 1), run + 1)
            } else {
                (best, 0)
            }
        })
        .0;
    let fence = "~".repeat(longest_fence.max(2) + 1);
    let body = format!(
        "## Automatically submitted crash report\n\nSent because the user explicitly enabled {CONFIG}. This report is public.\n\n\
         - Fingerprint: {fingerprint}\n- LARP version: {}\n- Platform: {}-{}\n\n\
         Only the redacted crashes.log is included. No ZIP, play.log, settings, environment variables, or game files were uploaded.\n\n\
         <details><summary>Crash log (last {} bytes maximum)</summary>\n\n{fence}text\n{log}\n{fence}\n\n</details>\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        log.len()
    );
    let report = write_report_body(&body)?;
    let body_path = report.0.to_string_lossy().into_owned();
    let destination = if let Some(number) = existing.lines().find(|s| !s.trim().is_empty()) {
        let number = number.trim();
        if !number.chars().all(|c| c.is_ascii_digit()) {
            bail!("gh returned an invalid issue number");
        }
        gh(&[
            "issue".into(),
            "comment".into(),
            number.into(),
            "--repo".into(),
            REPO.into(),
            "--body-file".into(),
            body_path.clone().into(),
        ])
        .context("commenting on existing crash issue")?;
        format!("existing issue #{number}")
    } else {
        gh(&[
            "issue".into(),
            "create".into(),
            "--repo".into(),
            REPO.into(),
            "--title".into(),
            title,
            "--body-file".into(),
            body_path.clone().into(),
        ])
        .context("creating crash issue")?
    };
    std::fs::write(&marker, fingerprint).with_context(|| format!("saving {}", marker.display()))?;
    println!("Crash report submitted to {destination}.");
    Ok(())
}

pub fn submit_previous_if_enabled(crash_log: &Path) {
    let Ok(root) = package_root() else {
        return;
    };
    if enabled(&root) {
        let is_regular_file = std::fs::symlink_metadata(crash_log)
            .is_ok_and(|metadata| metadata.file_type().is_file());
        if is_regular_file {
            if let Err(error) = submit(crash_log) {
                eprintln!("Automatic crash report was not submitted: {error:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_LOG, enabled, read_log_tail, redact, tail, write_report_body};
    #[test]
    fn submission_requires_explicit_opt_in() {
        let dir = std::env::temp_dir().join(format!("larp-report-opt-in-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!enabled(&dir));
        std::fs::write(dir.join(super::CONFIG), "enabled = false\n").unwrap();
        assert!(!enabled(&dir));
        std::fs::write(dir.join(super::CONFIG), "# user choice\nenabled = true\n").unwrap();
        assert!(enabled(&dir));
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn report_tail_is_bounded_without_splitting_utf8() {
        let s = format!("{}🦀", "x".repeat(MAX_LOG));
        let result = tail(&s);
        assert!(result.len() <= MAX_LOG && result.ends_with("🦀"));
    }
    #[test]
    fn large_crash_logs_are_read_from_the_tail_only() {
        let path = std::env::temp_dir().join(format!("larp-crash-tail-{}", std::process::id()));
        let mut bytes = vec![b'x'; MAX_LOG + 32];
        bytes.extend_from_slice(b"latest crash");
        std::fs::write(&path, bytes).unwrap();
        let log = read_log_tail(&path).unwrap();
        assert!(log.len() <= MAX_LOG);
        assert!(log.ends_with("latest crash"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn temporary_report_file_is_removed_after_use() {
        let report = write_report_body("crash details").unwrap();
        let path = report.0.clone();
        assert!(path.is_file());
        drop(report);
        assert!(!path.exists());
    }

    #[test]
    fn home_paths_are_redacted() {
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap();
        let s = redact(&format!("{home}/Larp/crashes.log"));
        assert!(!s.contains(&home));
        assert!(s.contains("<user-home>"));
    }
}
