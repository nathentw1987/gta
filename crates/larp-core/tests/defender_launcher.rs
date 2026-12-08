//! The Defender-exclusion launcher (`docs/launchers/2b-...RunAsAdmin.bat`)
//! hands the pipeline cache path to an elevated PowerShell. Its PowerShell
//! lines are run here through `cmd`, as the launcher runs them, with the
//! `*-MpPreference` call swapped for `Write-Output`: a path with spaces,
//! quotes, `&`, `%` or `$(...)` must come out as the same one path.
#![cfg(windows)]

use std::os::windows::process::CommandExt;
use std::process::Command;

const LAUNCHER: &str = include_str!("../../../docs/launchers/2b-Optional-Defender-Exclusion-RunAsAdmin.bat");

#[test]
fn the_cache_path_comes_from_config_get() {
    let line = LAUNCHER.lines().find(|l| l.starts_with("for /f") && l.contains("larp.exe")).expect("the larp.exe call");
    assert!(line.contains("config --get cache_dir"), "{line}");
    assert!(line.contains("\"delims=\""), "the whole line is the path: {line}");
}

#[test]
fn the_elevated_powershell_gets_the_cache_path_whole() {
    let lines: Vec<&str> = LAUNCHER.lines().map(str::trim).filter(|l| l.starts_with("powershell ")).collect();
    assert_eq!(lines.len(), 2, "the add and remove lines");
    let path = r"C:\Games\It's a $(Write-Output pwned) & 50%\Game.larp-cache\pipelines";
    for line in lines {
        let shown = line.replace("Add-MpPreference -ExclusionPath", "Write-Output");
        let shown = shown.replace("Remove-MpPreference -ExclusionPath", "Write-Output");
        assert_ne!(shown, line, "a *-MpPreference call");
        let out = Command::new("cmd").raw_arg("/d /c").raw_arg(&shown).env("PIPELINES", path).output().expect("cmd");
        let said = String::from_utf8_lossy(&out.stdout);
        assert_eq!(said.trim_end(), path, "{line}\nstderr: {}", String::from_utf8_lossy(&out.stderr));
    }
}
