#!/usr/bin/env python3
"""Decode indirect-argument views from LARP GPU capture byte reports."""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

OP_RE = re.compile(r"^op (?P<op>\d+) stage (?P<stage>.*)$")
VIEW_RE = re.compile(
    r"^\s{2}indirect arguments (?P<address>0x[0-9a-fA-F]+) "
    r"(?P<length>\d+) bytes(?: \((?P<note>.*)\))?$"
)
RECORDS_RE = re.compile(r"(?P<count>\d+) record\(s\) of (?P<stride>\d+) bytes")
KIND_RE = re.compile(r"\bkind\s+(\d+)\b")
WORD_RE = re.compile(r"^[0-9a-fA-F]{8}$")
FRAME_RE = re.compile(r"^frame-(\d+)-bytes\.txt$")

KIND_NAMES = {
    0: "draw",
    1: "draw-indexed",
    2: "dispatch",
    3: "mesh-dispatch",
}


@dataclass
class IndirectRecord:
    frame: int
    op: int
    shader: str
    address: int
    length: int
    kind: int | None
    count: int | None
    stride: int | None
    note: str
    host_status: str
    host_reason: str | None
    title_words: list[int] | None
    host_words: list[int] | None

    def as_report(self) -> dict[str, Any]:
        return {
            **asdict(self),
            "kind_name": KIND_NAMES.get(self.kind, "unknown"),
            "title_records": decode_records(
                self.title_words, self.kind, self.stride, self.count
            ),
            "host_records": decode_records(
                self.host_words, self.kind, self.stride, self.count
            ),
        }


def words_from_line(line: str, prefix: str) -> list[int] | None:
    text = line.strip()
    if not text.startswith(prefix):
        return None
    tokens = text[len(prefix) :].split()
    if not tokens or any(not WORD_RE.fullmatch(token) for token in tokens):
        return []
    return [int(token, 16) for token in tokens]


def decode_one(kind: int, words: list[int]) -> dict[str, int]:
    if kind == 0 and len(words) >= 4:
        return {
            "vertex_count": words[0],
            "instance_count": words[1],
            "start_vertex": words[2],
            "start_instance": words[3],
        }
    if kind == 1 and len(words) >= 5:
        base_vertex = words[3]
        if base_vertex & 0x80000000:
            base_vertex -= 0x100000000
        return {
            "index_count": words[0],
            "instance_count": words[1],
            "start_index": words[2],
            "base_vertex": base_vertex,
            "start_instance": words[4],
        }
    if kind in (2, 3) and len(words) >= 3:
        return {
            "group_count_x": words[0],
            "group_count_y": words[1],
            "group_count_z": words[2],
        }
    return {"raw_words": words}


def decode_records(
    words: list[int] | None,
    kind: int | None,
    stride: int | None,
    count: int | None,
) -> list[dict[str, int]] | None:
    if words is None:
        return None
    if stride is None or stride < 4 or stride % 4:
        return [{"raw_words": words}]
    words_per_record = stride // 4
    available = len(words) // words_per_record
    records = min(count if count is not None else available, available)
    return [
        (
            decode_one(kind, words[index * words_per_record : (index + 1) * words_per_record])
            if kind is not None
            else {"raw_words": words[index * words_per_record : (index + 1) * words_per_record]}
        )
        for index in range(records)
    ]


def parse_view_block(
    lines: list[str],
    start: int,
    frame: int,
    op: int,
    shader: str,
    match: re.Match[str],
) -> IndirectRecord:
    note = match.group("note") or ""
    address = int(match.group("address"), 16)
    length = int(match.group("length"))

    kind_match = KIND_RE.search(note)
    records_match = RECORDS_RE.search(note)
    kind = int(kind_match.group(1)) if kind_match else None
    count = int(records_match.group("count")) if records_match else None
    stride = int(records_match.group("stride")) if records_match else None

    host_status = "unknown"
    host_reason: str | None = None
    title_words: list[int] | None = None
    host_words: list[int] | None = None

    for line in lines[start + 1 : min(start + 6, len(lines))]:
        if OP_RE.match(line) or VIEW_RE.match(line):
            break
        if line.startswith(" host "):
            if ": same" in line and "host cut at the end" in line:
                host_status = "same-truncated"
                host_reason = "host copy is shorter than title data"
            elif ": same" in line:
                host_status = "same"
            elif ": DIFFERS" in line:
                host_status = "differs"
            elif "host not read:" in line:
                host_status = "not-read"
                host_reason = line.split("host not read:", 1)[1].split("; title", 1)[0].strip()
        elif line.startswith("    both "):
            both = words_from_line(line, "both ")
            if both is not None:
                title_words = both
                host_words = both
        elif line.startswith("    title "):
            title_words = words_from_line(line, "title ")
        elif line.startswith("    host "):
            host_words = words_from_line(line, "host ")

    return IndirectRecord(
        frame=frame,
        op=op,
        shader=shader,
        address=address,
        length=length,
        kind=kind,
        count=count,
        stride=stride,
        note=note,
        host_status=host_status,
        host_reason=host_reason,
        title_words=title_words,
        host_words=host_words,
    )


def parse_bytes_file(path: Path) -> list[IndirectRecord]:
    frame_match = FRAME_RE.match(path.name)
    if not frame_match:
        raise ValueError(f"not a frame byte report: {path.name}")
    frame = int(frame_match.group(1))
    lines = path.read_text(encoding="utf-8-sig").splitlines()
    records: list[IndirectRecord] = []
    current_op: int | None = None
    current_shader = ""

    for index, line in enumerate(lines):
        op_match = OP_RE.match(line)
        if op_match:
            current_op = int(op_match.group("op"))
            current_shader = op_match.group("stage")
            continue

        if current_op is None:
            continue

        view_match = VIEW_RE.match(line)
        if view_match:
            records.append(
                parse_view_block(
                    lines,
                    index,
                    frame,
                    current_op,
                    current_shader,
                    view_match,
                )
            )

    return records


def collect_records(
    folder: Path,
    frame: int | None = None,
    op: int | None = None,
    shader: str | None = None,
) -> list[IndirectRecord]:
    if not folder.is_dir():
        raise ValueError(f"capture folder does not exist: {folder}")

    found: list[IndirectRecord] = []
    for path in sorted(folder.glob("frame-*-bytes.txt")):
        frame_match = FRAME_RE.match(path.name)
        if frame_match is None:
            continue
        if frame is not None and int(frame_match.group(1)) != frame:
            continue
        for record in parse_bytes_file(path):
            if op is not None and record.op != op:
                continue
            if shader and shader.casefold() not in record.shader.casefold():
                continue
            found.append(record)
    return found


def render_text(records: list[IndirectRecord]) -> str:
    lines: list[str] = []
    for record in records:
        report = record.as_report()
        lines.append(
            f"frame {record.frame} op {record.op} shader {record.shader or '(unknown)'}"
        )
        lines.append(
            f"  buffer={record.address:#x} length={record.length} "
            f"kind={report['kind_name']} count={record.count} stride={record.stride} "
            f"host={record.host_status}"
        )
        if record.host_reason:
            lines.append(f"  host reason: {record.host_reason}")
        for label, decoded in (
            ("title", report["title_records"]),
            ("host", report["host_records"]),
        ):
            if decoded is None:
                if label == "title" and record.title_words is None:
                    lines.append("  title: unreadable")
                elif label == "host" and record.host_words is None:
                    lines.append("  host: unavailable")
                continue
            for index, values in enumerate(decoded):
                rendered = ", ".join(f"{key}={value}" for key, value in values.items())
                lines.append(f"  {label}[{index}]: {rendered}")
        lines.append("")
    return "\n".join(lines).rstrip()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Decode indirect arguments from LARP frame-<n>-bytes.txt captures."
    )
    parser.add_argument("capture_dir", type=Path, help="folder set by LARP_CAPTURE")
    parser.add_argument("--frame", type=int, help="only inspect this captured frame")
    parser.add_argument("--op", type=int, help="only inspect this operation index")
    parser.add_argument("--shader", help="case-insensitive substring of the shader hash")
    parser.add_argument("--json", action="store_true", help="emit structured JSON")
    args = parser.parse_args(argv)

    try:
        records = collect_records(args.capture_dir, args.frame, args.op, args.shader)
    except (OSError, ValueError) as error:
        print(f"indirect-report: {error}", file=sys.stderr)
        return 2

    if not records:
        print("indirect-report: no matching indirect-argument views found", file=sys.stderr)
        return 1

    if args.json:
        print(json.dumps([record.as_report() for record in records], indent=2))
    else:
        print(render_text(records))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
