#!/usr/bin/env python3
"""Compare two extracted LARP shader-replacement packages without modifying them."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path
from typing import Dict, Iterable, List, Optional


SUMMARY_FIELDS = ("usable", "with_structure_views", "with_interface", "refused")
SUMMARY_PATTERN = re.compile(
    r"\b(usable|with_structure_views|with_interface|refused)=(\d+)\b",
    re.IGNORECASE,
)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def snapshot_directory(directory: Path) -> Dict[str, dict]:
    """Return a stable relative-path inventory of regular files in a directory."""
    root = Path(directory)
    if not root.is_dir():
        raise ValueError("{} is not a directory".format(root))

    inventory = {}
    for path in sorted(root.rglob("*"), key=lambda item: (item.as_posix().casefold(), item.as_posix())):
        if path.is_symlink() or not path.is_file():
            continue
        relative = path.relative_to(root).as_posix()
        inventory[relative] = {
            "size": path.stat().st_size,
            "sha256": sha256_file(path),
        }
    return inventory


def compare_snapshots(old_files: Dict[str, dict], new_files: Dict[str, dict]) -> dict:
    old_paths = set(old_files)
    new_paths = set(new_files)
    shared_paths = old_paths & new_paths

    changed = []
    unchanged = []
    for path in sorted(shared_paths):
        if old_files[path]["sha256"] == new_files[path]["sha256"]:
            unchanged.append(path)
        else:
            changed.append({
                "path": path,
                "old": old_files[path],
                "new": new_files[path],
            })

    return {
        "old_files": len(old_files),
        "new_files": len(new_files),
        "added": [
            {"path": path, **new_files[path]}
            for path in sorted(new_paths - old_paths)
        ],
        "removed": [
            {"path": path, **old_files[path]}
            for path in sorted(old_paths - new_paths)
        ],
        "changed": changed,
        "unchanged": unchanged,
    }


def compare_directories(old_directory: Path, new_directory: Path) -> dict:
    return compare_snapshots(
        snapshot_directory(old_directory),
        snapshot_directory(new_directory),
    )


def interface_summary(paths: Iterable[str]) -> dict:
    """Summarize matching DXIL/interface sidecars without assuming they are mandatory."""
    files = set(paths)
    dxil_files = {path for path in files if path.lower().endswith(".dxil")}
    interface_files = {
        path for path in files if path.lower().endswith(".interface")
    }
    expected_interfaces = {
        str(Path(path).with_suffix(".interface")).replace("\\", "/")
        for path in dxil_files
    }
    expected_dxil = {
        str(Path(path).with_suffix(".dxil")).replace("\\", "/")
        for path in interface_files
    }

    return {
        "dxil": len(dxil_files),
        "interface": len(interface_files),
        "paired": len(dxil_files & expected_dxil),
        "dxil_without_interface": sorted(dxil_files - expected_dxil),
        "orphan_interfaces": sorted(interface_files - expected_interfaces),
    }


def parse_log(log_path: Path) -> dict:
    """Extract the last replacement summary and static-sampler line from a play log."""
    path = Path(log_path)
    if not path.is_file():
        raise ValueError("{} is not a file".format(path))

    replacement_summary = None
    static_samplers = None
    with path.open("r", encoding="utf-8-sig", errors="replace") as stream:
        for raw_line in stream:
            line = raw_line.strip()
            lowered = line.casefold()
            if "shader replacements:" in lowered:
                fields = {
                    key.casefold(): int(value)
                    for key, value in SUMMARY_PATTERN.findall(line)
                }
                if fields:
                    replacement_summary = {"line": line, **fields}
            if "static samplers" in lowered:
                static_samplers = line

    return {
        "shader_replacements": replacement_summary,
        "static_samplers": static_samplers,
    }


def build_report(
    old_directory: Path,
    new_directory: Path,
    old_log: Optional[Path] = None,
    new_log: Optional[Path] = None,
) -> dict:
    old_files = snapshot_directory(old_directory)
    new_files = snapshot_directory(new_directory)
    return {
        "old": {
            "directory": str(old_directory),
            "file_count": len(old_files),
            "interfaces": interface_summary(old_files),
            "log": parse_log(old_log) if old_log else None,
        },
        "new": {
            "directory": str(new_directory),
            "file_count": len(new_files),
            "interfaces": interface_summary(new_files),
            "log": parse_log(new_log) if new_log else None,
        },
        "diff": compare_snapshots(old_files, new_files),
    }


def _format_log(label: str, log: Optional[dict]) -> List[str]:
    if log is None:
        return []
    lines = []
    summary = log["shader_replacements"]
    if summary is not None:
        values = ", ".join(
            "{}={}".format(field, summary[field])
            for field in SUMMARY_FIELDS
            if field in summary
        )
        lines.append("{} shader replacements: {}".format(label, values or summary["line"]))
    if log["static_samplers"] is not None:
        lines.append("{} {}".format(label, log["static_samplers"]))
    return lines


def format_report(report: dict) -> str:
    diff = report["diff"]
    lines = [
        "Shader replacement package comparison",
        "Old: {}".format(report["old"]["directory"]),
        "New: {}".format(report["new"]["directory"]),
        (
            "Files: old={old_files}, new={new_files}, added={added}, "
            "removed={removed}, changed={changed}, unchanged={unchanged}"
        ).format(
            old_files=diff["old_files"],
            new_files=diff["new_files"],
            added=len(diff["added"]),
            removed=len(diff["removed"]),
            changed=len(diff["changed"]),
            unchanged=len(diff["unchanged"]),
        ),
    ]

    for label in ("old", "new"):
        summary = report[label]["interfaces"]
        lines.append(
            "{} sidecars: DXIL={dxil}, interface={interface}, paired={paired}, "
            "DXIL without interface={missing}, orphan interface={orphan}".format(
                label.capitalize(),
                dxil=summary["dxil"],
                interface=summary["interface"],
                paired=summary["paired"],
                missing=len(summary["dxil_without_interface"]),
                orphan=len(summary["orphan_interfaces"]),
            )
        )
        for path in summary["dxil_without_interface"]:
            lines.append("  {} DXIL has no .interface: {}".format(label, path))
        for path in summary["orphan_interfaces"]:
            lines.append("  {} orphan .interface: {}".format(label, path))

    for group, marker in (("added", "+"), ("removed", "-")):
        for item in diff[group]:
            lines.append(
                "{} {} ({} bytes, sha256 {})".format(
                    marker, item["path"], item["size"], item["sha256"]
                )
            )
    for item in diff["changed"]:
        lines.append(
            "~ {} (old {} bytes, sha256 {} -> new {} bytes, sha256 {})".format(
                item["path"],
                item["old"]["size"],
                item["old"]["sha256"],
                item["new"]["size"],
                item["new"]["sha256"],
            )
        )

    lines.extend(_format_log("Old", report["old"]["log"]))
    lines.extend(_format_log("New", report["new"]["log"]))
    return "\n".join(lines)


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Compare two extracted shader-replacement directories and optional play logs."
    )
    parser.add_argument("old_directory", type=Path)
    parser.add_argument("new_directory", type=Path)
    parser.add_argument("--old-log", type=Path)
    parser.add_argument("--new-log", type=Path)
    parser.add_argument("--json", action="store_true", help="write the full report as JSON")
    args = parser.parse_args(argv)

    try:
        report = build_report(
            args.old_directory,
            args.new_directory,
            args.old_log,
            args.new_log,
        )
    except (OSError, ValueError) as error:
        print("error: {}".format(error), file=sys.stderr)
        return 2

    if args.json:
        print(json.dumps(report, indent=2, sort_keys=True))
    else:
        print(format_report(report))
    return 0


if __name__ == "__main__":
    sys.exit(main())
