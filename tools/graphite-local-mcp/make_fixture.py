#!/usr/bin/env python3
"""Create an isolated fictional Graphite SQLite library for desktop connector tests."""

from contextlib import closing
import json
from pathlib import Path
import sqlite3
from tempfile import mkdtemp


def main():
    root = Path(mkdtemp(prefix="graphite-mcp-fictional-", dir="/private/tmp"))
    (root / ".graphite-mcp-fixture").write_text("fictional graphite mcp fixture\n", encoding="utf-8")
    timestamp = "2026-12-01T11:58:00Z"
    with closing(sqlite3.connect(root / "fixture.sqlite")) as connection:
        connection.executescript("""
            CREATE TABLE meetings(id TEXT PRIMARY KEY, title TEXT, created_at TEXT);
            CREATE TABLE transcripts(id TEXT PRIMARY KEY, meeting_id TEXT, transcript TEXT, timestamp TEXT,
                                     audio_start_time REAL, audio_end_time REAL, speaker TEXT);
            CREATE TABLE summary_processes(meeting_id TEXT PRIMARY KEY, status TEXT, result TEXT);
        """)
        meeting_id = "fictional-glider-check"
        connection.execute("INSERT INTO meetings VALUES (?, ?, ?)",
                           (meeting_id, "Fictional Paper Glider Check", timestamp))
        connection.executemany("INSERT INTO transcripts VALUES (?, ?, ?, ?, ?, ?, ?)", [
            ("fictional-1", meeting_id, "The crew discussed paper gliders.", timestamp, 5.0, 8.0, "Speaker 1"),
            ("fictional-2", meeting_id, "The crew chose a marker phrase: Harbor Apricot 7531.",
             timestamp, 18.0, 21.0, "Speaker 2"),
            ("fictional-3", meeting_id, "They will take one practice flight.",
             timestamp, 24.0, 27.0, "Speaker 1"),
        ])
        connection.execute("INSERT INTO summary_processes VALUES (?, ?, ?)", (
            meeting_id, "completed", json.dumps({"markdown": "The crew selected a marker phrase and a practice flight."}),
        ))
        connection.commit()
    print(root)


if __name__ == "__main__":
    main()
