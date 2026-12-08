from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from indirect_report import collect_records, decode_one, parse_bytes_file


SAME_CAPTURE = """draw bytes (LARP_DUMP_DRAW_BYTES)
op 121 stage f22a76fcb967ee59
  indirect arguments 0x1234 12 bytes (kind 2, 1 record(s) of 12 bytes, as the execution reads them)
 host 0x1234 upload: same
    both 00000002 00000003 00000004
"""


DIFF_CAPTURE = """op 121 stage f22a76fcb967ee59
  indirect arguments 0x1234 12 bytes (kind 2, 1 record(s) of 12 bytes, as the execution reads them)
 host 0x1234 upload: DIFFERS (4 of 12 bytes)
    title 00000002 00000003 00000004
    host 00000002 00000009 00000004
"""


UNREAD_CAPTURE = """op 121 stage f22a76fcb967ee59
  indirect arguments 0x1234 12 bytes (kind 2, 1 record(s) of 12 bytes, as the execution reads them)
 host not read: clamped into the scratch buffer in parts: not read; title read
    title 00000002 00000003 00000004
"""


TRUNCATED_CAPTURE = """op 123 stage f22a76fcb967ee59
  indirect arguments 0x9abc 12 bytes (kind 2, 1 record(s) of 12 bytes, as the execution reads them)
 host 0x9abc upload: same (host cut at the end of what it holds)
    both 00000002 00000003 00000004
"""


MULTI_CAPTURE = """op 122 stage f22a76fcb967ee59
  indirect arguments 0x5678 24 bytes (kind 2, 2 record(s) of 12 bytes, as the execution reads them)
 host 0x5678 upload: same
    both 00000001 00000002 00000003 00000004 00000005 00000006
"""


class IndirectReportTests(unittest.TestCase):
    def write_capture(self, folder: Path, text: str, frame: int = 17) -> Path:
        path = folder / f"frame-{frame}-bytes.txt"
        path.write_text(text, encoding="utf-8")
        return path

    def test_decodes_dispatch_arguments_from_matching_host_copy(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            folder = Path(temporary)
            self.write_capture(folder, SAME_CAPTURE)
            records = collect_records(folder, frame=17, op=121, shader="F22A76")
        self.assertEqual(len(records), 1)
        record = records[0]
        self.assertEqual(record.address, 0x1234)
        self.assertEqual(record.host_status, "same")
        self.assertEqual(
            record.as_report()["title_records"],
            [{"group_count_x": 2, "group_count_y": 3, "group_count_z": 4}],
        )
        self.assertEqual(record.as_report()["host_records"], record.as_report()["title_records"])

    def test_reports_different_title_and_host_values(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "frame-17-bytes.txt"
            path.write_text(DIFF_CAPTURE, encoding="utf-8")
            record = parse_bytes_file(path)[0]
        self.assertEqual(record.host_status, "differs")
        self.assertEqual(record.title_words, [2, 3, 4])
        self.assertEqual(record.host_words, [2, 9, 4])
        self.assertEqual(
            record.as_report()["host_records"],
            [{"group_count_x": 2, "group_count_y": 9, "group_count_z": 4}],
        )

    def test_keeps_title_values_when_host_copy_was_not_read(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "frame-17-bytes.txt"
            path.write_text(UNREAD_CAPTURE, encoding="utf-8")
            record = parse_bytes_file(path)[0]
        self.assertEqual(record.host_status, "not-read")
        self.assertIn("scratch buffer", record.host_reason or "")
        self.assertEqual(record.title_words, [2, 3, 4])
        self.assertIsNone(record.host_words)

    def test_marks_a_short_host_copy_as_truncated(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "frame-17-bytes.txt"
            path.write_text(TRUNCATED_CAPTURE, encoding="utf-8")
            record = parse_bytes_file(path)[0]
        self.assertEqual(record.host_status, "same-truncated")
        self.assertIn("shorter than title", record.host_reason or "")

    def test_decodes_multiple_records_using_the_reported_stride(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "frame-17-bytes.txt"
            path.write_text(MULTI_CAPTURE, encoding="utf-8")
            record = parse_bytes_file(path)[0]
        self.assertEqual(record.count, 2)
        self.assertEqual(
            record.as_report()["title_records"],
            [
                {"group_count_x": 1, "group_count_y": 2, "group_count_z": 3},
                {"group_count_x": 4, "group_count_y": 5, "group_count_z": 6},
            ],
        )

    def test_decodes_signed_base_vertex(self) -> None:
        decoded = decode_one(1, [12, 2, 5, 0xFFFFFFFF, 7])
        self.assertEqual(decoded["base_vertex"], -1)

    def test_filters_out_non_matching_operations(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            folder = Path(temporary)
            self.write_capture(folder, SAME_CAPTURE)
            self.assertEqual(collect_records(folder, op=120), [])
            self.assertEqual(collect_records(folder, shader="different"), [])


if __name__ == "__main__":
    unittest.main()
