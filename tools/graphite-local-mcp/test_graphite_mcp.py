import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from graphite_mcp import Access, Paths, Server, ToolError, open_readonly


SCRIPT = Path(__file__).with_name("graphite_mcp.py")
INITIAL = """
CREATE TABLE meetings(id TEXT PRIMARY KEY, title TEXT NOT NULL, created_at TEXT, updated_at TEXT, folder_path TEXT);
CREATE TABLE transcripts(id TEXT PRIMARY KEY, meeting_id TEXT, transcript TEXT, timestamp TEXT,
                         audio_start_time REAL, audio_end_time REAL, speaker TEXT);
CREATE TABLE summary_processes(meeting_id TEXT PRIMARY KEY, status TEXT, result TEXT, error TEXT, metadata TEXT);
"""
MARKER = b"fictional graphite mcp fixture\n"


class LocalMCPTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory(dir="/private/tmp")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / ".graphite-mcp-fixture").write_bytes(MARKER)
        self.database = self.root / "fixture.sqlite"
        self.writer = sqlite3.connect(self.database)
        self.addCleanup(self.writer.close)
        self.writer.executescript(INITIAL)
        for meeting_id, title, when in (
            ("fictional-one", "Paper Glider Review", "2026-12-01T16:00:00Z"),
            ("fictional-two", "Pinecone Test", "2026-12-02T11:00:00-05:00"),
            ("fictional-later", "Second Pinecone Test", "2026-12-02T16:00:00Z"),
            ("draft-only", "Hidden Draft", "2026-12-03T16:00:00Z"),
        ):
            self.writer.execute("INSERT INTO meetings VALUES (?, ?, ?, ?, ?)",
                                (meeting_id, title, when, when, "/should/never/be/read"))
        self.long_text = "例" * 12_001 + " end"
        self.writer.executemany("INSERT INTO transcripts VALUES (?, ?, ?, ?, ?, ?, ?)", [
            ("z", "fictional-one", "First at tie", "2026-12-01T15:15:00Z", 1.0, 2.0, None),
            ("a", "fictional-one", "Second at tie", "2026-12-01T15:15:00Z", 1.0, 2.0, "Speaker A"),
            ("long", "fictional-one", self.long_text, "2026-12-01T15:15:02Z", 3.0, 5.0, None),
            ("legacy", "fictional-one", "Last with no offsets", None, None, None, None),
            ("t", "fictional-two", "A KAPPA% marker", "2026-12-02T16:29:00Z", 4.0, 8.0, "Speaker B"),
            ("t2", "fictional-later", "A KAPPA marker", "2026-12-02T16:29:00Z", None, None, None),
        ])
        self.writer.execute("INSERT INTO summary_processes VALUES (?, ?, ?, ?, ?)", (
            "fictional-one", "completed", json.dumps({"markdown": "Visible paper glider summary.", "reasoning": "secret"}),
            "internal error", "private metadata"))
        self.writer.execute("INSERT INTO summary_processes VALUES (?, ?, ?, ?, ?)", (
            "draft-only", "completed", json.dumps({"markdown": "Draft secret"}), None, None))
        self.writer.commit()
        self.paths = Paths(self.root)
        self.client = Server(self.paths, "codex")
        self.access = Access(self.paths.access, "codex")
        self.access.change(True)

    def tool(self, name, **args):
        response = self.client.tools_call(name, args)
        return json.loads(response["content"][0]["text"])

    def test_list_date_order_paging_and_literal_search_without_body_disclosure(self):
        first = self.tool("list_meetings", limit=1)
        self.assertEqual(first["meetings"][0]["meeting_id"], "fictional-two")
        second = self.tool("list_meetings", limit=1, cursor=first["next_cursor"])
        self.assertEqual(second["meetings"][0]["meeting_id"], "fictional-later")
        days = self.tool("list_meetings", after_date="2026-12-01", before_date="2026-12-02")
        self.assertEqual([m["meeting_id"] for m in days["meetings"]], ["fictional-one"])
        found = self.tool("search_meetings", query="kappa%")
        self.assertEqual([m["meeting_id"] for m in found["meetings"]], ["fictional-two"])
        self.assertEqual(set(found["meetings"][0]), {"meeting_id", "title", "saved_at"})
        self.assertEqual(self.tool("search_meetings", query="hidden")["meetings"], [])

    def test_complete_pagination_with_ties_nulls_and_split_unicode(self):
        cursor = None
        pages = []
        for _ in range(10):
            args = {"cursor": cursor} if cursor else {}
            page = self.tool("get_meeting_transcript", meeting_id="fictional-one", limit=1, **args)
            self.assertEqual(page["total_segments"], 4)
            pages.extend(page["segments"])
            cursor = page["next_cursor"]
            if cursor is None:
                break
        self.assertIsNone(cursor)
        self.assertEqual([piece["segment_id"] for piece in pages], ["z", "a", "long", "long", "legacy"])
        self.assertEqual(pages[3]["character_offset"], 12_000)
        self.assertTrue(pages[2]["continues"])
        self.assertEqual(pages[2]["text"] + pages[3]["text"], self.long_text)
        self.assertIsNone(pages[-1]["timestamp"])
        self.assertIsNone(pages[0]["speaker"])
        self.assertEqual(pages[1]["start_second"], 1.0)

    def test_optional_timestamp_excerpt_retains_full_lookup_for_legacy_lines(self):
        excerpt = self.tool("get_meeting_transcript", meeting_id="fictional-one",
                            start_second=1.5, end_second=3)
        self.assertEqual([item["segment_id"] for item in excerpt["segments"]], ["z", "a"])
        self.assertEqual(excerpt["untimed_segments_omitted"], 1)
        full = self.tool("get_meeting_transcript", meeting_id="fictional-one")
        self.assertEqual(full["total_segments"], 4)
        self.assertEqual(full["untimed_segments_omitted"], 0)
        with self.assertRaisesRegex(ToolError, "must precede"):
            self.tool("get_meeting_transcript", meeting_id="fictional-one", start_second=2, end_second=2)

    def test_cursors_expire_on_tampering_retranscription_and_other_meeting(self):
        cursor = self.tool("get_meeting_transcript", meeting_id="fictional-one", limit=1)["next_cursor"]
        with self.assertRaisesRegex(ToolError, "Cursor"):
            self.tool("get_meeting_transcript", meeting_id="fictional-two", cursor=cursor)
        with self.assertRaisesRegex(ToolError, "Cursor"):
            self.tool("get_meeting_transcript", meeting_id="fictional-one", cursor="x" + cursor)
        self.writer.execute("UPDATE transcripts SET speaker='Revised' WHERE id='a'")
        self.writer.commit()
        with self.assertRaisesRegex(ToolError, "transcript changed"):
            self.tool("get_meeting_transcript", meeting_id="fictional-one", cursor=cursor)

    def test_visible_summary_only_and_saved_rows(self):
        result = self.tool("get_meeting_summary", meeting_id="fictional-one")
        self.assertTrue(result["summary_available"])
        self.assertEqual(result["summary_markdown"], "Visible paper glider summary.")
        self.assertNotIn("secret", json.dumps(result))
        for tool in ("get_meeting_summary", "get_meeting_transcript"):
            with self.assertRaisesRegex(ToolError, "Saved meeting unavailable"):
                self.tool(tool, meeting_id="draft-only")
        self.writer.execute("UPDATE summary_processes SET result=? WHERE meeting_id='fictional-one'",
                            (json.dumps({"markdown": "<thinking> private analysis"}),))
        self.writer.commit()
        self.assertFalse(self.tool("get_meeting_summary", meeting_id="fictional-one")["summary_available"])

    def test_revocation_isolated_and_checked_before_open_and_output(self):
        other = Server(self.paths, "claude-desktop")
        with patch("graphite_mcp.open_readonly") as opening:
            with self.assertRaisesRegex(ToolError, "Access disabled"):
                other.tools_call("list_meetings", {})
        opening.assert_not_called()

        start = self.access.current()
        with patch.object(self.client.access, "current", side_effect=[start, ToolError("revoked during operation")]):
            with self.assertRaisesRegex(ToolError, "revoked during operation"):
                self.tool("get_meeting_transcript", meeting_id="fictional-one")
        self.access.change(False)
        with self.assertRaisesRegex(ToolError, "Access disabled"):
            self.tool("get_meeting_transcript", meeting_id="fictional-one")
        self.access.change(True)
        self.assertNotEqual(self.access.current(), start)

    def test_readonly_wal_and_legacy_columns(self):
        self.writer.execute("PRAGMA journal_mode = WAL")
        self.writer.execute("UPDATE meetings SET title='WAL committed' WHERE id='fictional-one'")
        self.writer.commit()
        self.assertTrue(self.tool("search_meetings", query="WAL committed")["meetings"])
        with open_readonly(self.database) as reader:
            with self.assertRaises(sqlite3.OperationalError):
                reader.execute("DELETE FROM transcripts")
        self.writer.executescript("""
            ALTER TABLE transcripts RENAME TO modern;
            CREATE TABLE transcripts AS SELECT id, meeting_id, transcript, timestamp FROM modern;
            DROP TABLE modern;
        """)
        legacy = self.tool("get_meeting_transcript", meeting_id="fictional-two")
        self.assertEqual(legacy["total_segments"], 1)
        self.assertIsNone(legacy["segments"][0]["speaker"])
        self.assertIsNone(legacy["segments"][0]["start_second"])

    def test_subprocess_fixture_with_explicit_grant_and_protocol(self):
        command = [sys.executable, str(SCRIPT), "--fixture", str(self.root), "serve", "--client", "codex"]
        payloads = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25"}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call",
             "params": {"name": "get_meeting_summary", "arguments": {"meeting_id": "fictional-one"}}},
        ]
        proc = subprocess.run(command, input="".join(json.dumps(item) + "\n" for item in payloads),
                              text=True, capture_output=True, timeout=10, check=True)
        self.assertEqual(proc.stderr, "")
        results = [json.loads(line) for line in proc.stdout.splitlines()]
        self.assertEqual([row["id"] for row in results], [1, 2, 3])
        self.assertEqual(len(results[1]["result"]["tools"]), 4)
        self.assertIn("Visible paper glider summary", results[2]["result"]["content"][0]["text"])

    def test_fixture_mode_refuses_linked_database_never_falls_back(self):
        link_dir = self.root / "linked"
        link_dir.mkdir(mode=0o700)
        (link_dir / ".graphite-mcp-fixture").write_bytes(MARKER)
        (link_dir / "fixture.sqlite").symlink_to(self.database)
        with self.assertRaisesRegex(ToolError, "Fixture mode"):
            Paths(link_dir)
        (link_dir / "fixture.sqlite").unlink()
        os.link(self.database, link_dir / "fixture.sqlite")
        with self.assertRaisesRegex(ToolError, "Fixture mode"):
            Paths(link_dir)
        with self.assertRaisesRegex(ToolError, "Fixture mode"):
            Paths(self.root / "absent")


if __name__ == "__main__":
    unittest.main()
