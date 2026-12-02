"""Unified persistence primitives for SQLite WAL stores and atomic JSON/text config writes."""

from __future__ import annotations

import json
import os
import sqlite3
import tempfile
from contextlib import closing
from pathlib import Path
from typing import Any


def connect_sqlite(
    path: str | Path,
    *,
    row_factory: Any = sqlite3.Row,
    timeout: float = 15.0,
    check_same_thread: bool = False,
    read_only: bool = False,
) -> sqlite3.Connection:
    """Open a SQLite connection with consistent WAL + busy_timeout settings."""
    target = Path(path)
    if read_only:
        conn = sqlite3.connect(target.resolve().as_uri() + "?mode=ro", uri=True, timeout=timeout)
    else:
        target.parent.mkdir(parents=True, exist_ok=True)
        conn = sqlite3.connect(target, timeout=timeout, check_same_thread=check_same_thread)
        conn.execute("PRAGMA journal_mode=WAL")
        conn.execute("PRAGMA synchronous=NORMAL")
        conn.execute("PRAGMA busy_timeout=5000")
    if row_factory is not None:
        conn.row_factory = row_factory
    return conn


class SqliteStoreMixin:
    """Shared connection and health-check helpers for SQLite-backed stores."""

    db_row_factory: Any = sqlite3.Row

    def _sqlite_path(self) -> Path:
        target = getattr(self, "path", None) or getattr(self, "_path", None)
        if target is None:
            raise AttributeError("SQLite store missing path/_path attribute")
        return Path(target)

    def _open_sqlite(self, *, row_factory: Any = ...) -> sqlite3.Connection:
        factory = self.db_row_factory if row_factory is ... else row_factory
        return connect_sqlite(self._sqlite_path(), row_factory=factory)

    def integrity_check(self) -> tuple[bool, str]:
        """Run SQLite PRAGMA quick_check and return (ok, detail)."""
        target = self._sqlite_path()
        if not target.exists():
            return True, "not initialized"
        try:
            with closing(connect_sqlite(target, row_factory=None, read_only=True)) as db:
                rows = db.execute("PRAGMA quick_check").fetchall()
            messages = [str(row[0]) for row in rows if row]
            ok = messages == ["ok"]
            return ok, "; ".join(messages) or "unknown"
        except sqlite3.Error as exc:
            return False, str(exc)


def atomic_write_text(path: str | Path, content: str, *, mode: int | None = None) -> None:
    """Write text atomically using a sibling temp file, fsync, and os.replace."""
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=f"{target.name}.", suffix=".tmp", dir=str(target.parent))
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(content)
            handle.flush()
            os.fsync(handle.fileno())
        if mode is not None:
            try:
                os.chmod(tmp_path, mode)
            except OSError:
                pass
        os.replace(tmp_path, target)
    finally:
        if tmp_path.exists():
            try:
                tmp_path.unlink()
            except OSError:
                pass


def atomic_write_json(path: str | Path, data: Any, *, mode: int | None = None) -> None:
    """Serialize JSON cleanly and persist via atomic_write_text."""
    atomic_write_text(path, json.dumps(data, ensure_ascii=False, indent=2) + "\n", mode=mode)
