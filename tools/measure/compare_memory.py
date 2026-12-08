#!/usr/bin/env python3
"""Compare two larp-memory-pressure@1 summaries for an A/B run.

The sampler writes one summary JSON beside each CSV capture. This tool compares
those summaries without treating unavailable counters as zero. It uses only the
Python standard library and does not need the game or Windows to run.
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path

SCHEMA = "larp-memory-pressure@1"

# direction describes which change is desirable for the candidate run.
METRICS = (
    ("peak_process_working_set_mib", "Peak process working set", "MiB", "lower"),
    ("peak_process_private_mib", "Peak process private commit", "MiB", "lower"),
    ("peak_system_commit_mib", "Peak system commit", "MiB", "lower"),
    ("min_commit_headroom_mib", "Minimum commit headroom", "MiB", "higher"),
    ("min_physical_available_mib", "Minimum physical memory available", "MiB", "higher"),
    ("peak_pages_input_per_sec", "Peak system pages input", "pages/s", "lower"),
    ("peak_page_reads_per_sec", "Peak system page reads", "reads/s", "lower"),
    ("peak_disk_read_mib_per_sec", "Peak system disk reads", "MiB/s", "lower"),
    ("peak_disk_read_latency_ms", "Peak disk read latency", "ms", "lower"),
    ("process_page_faults_delta", "Process page-fault delta (soft + hard)", "faults", "lower"),
)


def _number(value: object, name: str, *, integer: bool = False) -> int | float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"{name} must be a number")
    if integer and not isinstance(value, int):
        raise ValueError(f"{name} must be an integer")
    number = float(value)
    if not math.isfinite(number) or number < 0:
        raise ValueError(f"{name} must be finite and non-negative")
    return int(number) if integer else number


def load_summary(path: Path) -> dict:
    try:
        summary = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        raise ValueError(f"{path}: invalid JSON: {exc}") from exc

    if not isinstance(summary, dict) or summary.get("schema") != SCHEMA:
        raise ValueError(f"{path}: expected schema {SCHEMA!r}")

    pid = _number(summary.get("pid"), "pid", integer=True)
    if pid == 0:
        raise ValueError(f"{path}: pid must be positive")

    started = summary.get("started_utc")
    if not isinstance(started, str) or not started:
        raise ValueError(f"{path}: started_utc must be a non-empty string")

    duration = _number(summary.get("duration_sec_requested"), "duration_sec_requested")
    interval = _number(summary.get("interval_ms"), "interval_ms", integer=True)
    if duration <= 0 or interval <= 0:
        raise ValueError(f"{path}: duration_sec_requested and interval_ms must be positive")

    raw_metrics = summary.get("metrics")
    if not isinstance(raw_metrics, dict):
        raise ValueError(f"{path}: metrics must be an object")

    samples = _number(raw_metrics.get("samples"), "metrics.samples", integer=True)
    if samples == 0:
        raise ValueError(f"{path}: metrics.samples must be positive")

    metrics: dict[str, int | float | None] = {"samples": samples}
    for key, _label, _unit, _direction in METRICS:
        value = raw_metrics.get(key)
        metrics[key] = None if value is None else _number(value, f"metrics.{key}")

    return {
        "file": path.name,
        "pid": pid,
        "started_utc": started,
        "duration_sec_requested": duration,
        "interval_ms": interval,
        "metrics": metrics,
    }


def _metadata(summary: dict) -> dict:
    return {
        "file": summary["file"],
        "pid": summary["pid"],
        "started_utc": summary["started_utc"],
        "duration_sec_requested": summary["duration_sec_requested"],
        "interval_ms": summary["interval_ms"],
        "samples": summary["metrics"]["samples"],
    }


def compare_summaries(baseline: dict, candidate: dict) -> dict:
    rows = []
    for key, label, unit, direction in METRICS:
        before = baseline["metrics"].get(key)
        after = candidate["metrics"].get(key)
        delta = after - before if before is not None and after is not None else None
        percent = delta / abs(before) * 100.0 if delta is not None and before != 0 else None

        if delta is None:
            status = "n/a"
        elif math.isclose(delta, 0.0, rel_tol=0.0, abs_tol=1e-12):
            status = "unchanged"
        elif (delta < 0) == (direction == "lower"):
            status = "better"
        else:
            status = "worse"

        rows.append({
            "key": key,
            "label": label,
            "unit": unit,
            "baseline": before,
            "candidate": after,
            "delta": delta,
            "change_percent": percent,
            "status": status,
        })

    return {
        "schema": "larp-memory-ab-compare@1",
        "baseline": _metadata(baseline),
        "candidate": _metadata(candidate),
        "metrics": rows,
    }


def _format_value(value: int | float | None, unit: str) -> str:
    if value is None:
        return "n/a"
    if unit in ("faults", "pages/s", "reads/s"):
        return f"{value:,.0f}"
    return f"{value:,.1f}"


def render_markdown(result: dict) -> str:
    baseline = result["baseline"]
    candidate = result["candidate"]
    lines = [
        "# Memory A/B comparison",
        "",
        f"- Baseline: {baseline['file']} (PID {baseline['pid']}, {baseline['samples']} samples, "
        f"{baseline['duration_sec_requested']:g}s requested, {baseline['interval_ms']}ms interval)",
        f"- Candidate: {candidate['file']} (PID {candidate['pid']}, {candidate['samples']} samples, "
        f"{candidate['duration_sec_requested']:g}s requested, {candidate['interval_ms']}ms interval)",
        "",
        "| Metric | Baseline | Candidate | Δ (candidate − baseline) | Result |",
        "|---|---:|---:|---:|---|",
    ]

    for row in result["metrics"]:
        unit = row["unit"]
        delta = row["delta"]
        if delta is None:
            delta_text = "n/a"
        else:
            delta_text = f"{delta:+,.1f} {unit}"
            if row["change_percent"] is not None:
                delta_text += f" ({row['change_percent']:+.1f}%)"
        lines.append(
            f"| {row['label']} ({unit}) | "
            f"{_format_value(row['baseline'], unit)} | "
            f"{_format_value(row['candidate'], unit)} | "
            f"{delta_text} | {row['status']} |"
        )

    lines.extend([
        "",
        "Lower is better for peaks and I/O rates; higher is better for available physical memory and commit headroom.",
        "Process page-fault delta includes soft and hard faults. Use system Pages Input/sec and Page Reads/sec as paging signals.",
        "Unavailable counters are shown as n/a, never as zero.",
    ])
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Compare two larp-memory-pressure@1 summary JSON files from an A/B memory capture."
    )
    parser.add_argument("baseline", type=Path, help="baseline .summary.json")
    parser.add_argument("candidate", type=Path, help="candidate .summary.json")
    parser.add_argument("--format", choices=("markdown", "json"), default="markdown")
    args = parser.parse_args(argv)

    try:
        baseline = load_summary(args.baseline)
        candidate = load_summary(args.candidate)
        result = compare_summaries(baseline, candidate)
    except (OSError, ValueError) as exc:
        print(f"compare_memory.py: {exc}", file=sys.stderr)
        return 2

    if args.format == "json":
        print(json.dumps(result, indent=2, allow_nan=False))
    else:
        print(render_markdown(result), end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
