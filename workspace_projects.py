"""Registered project folders and isolated workspaces in one local service process."""

import asyncio
import hashlib
import os
import sqlite3
from contextlib import closing
from pathlib import Path


class WorkspaceProjects:
    def __init__(self, root, base_profiles=None):
        self.root = Path(root).resolve(strict=True)
        self.base_profiles = base_profiles
        self.path = self.root / ".workbench" / "projects.db"
        self.path.parent.mkdir(exist_ok=True)
        with closing(self._conn()) as db, db:
            db.execute("CREATE TABLE IF NOT EXISTS projects (id TEXT PRIMARY KEY, path TEXT UNIQUE NOT NULL)")
            db.execute("CREATE TABLE IF NOT EXISTS preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        self.register(str(self.root))
        self.services = {}
        self.refreshers = {}
        self.runners = []
        self.lock = asyncio.Lock()

    def _conn(self):
        return sqlite3.connect(self.path, timeout=10)

    @staticmethod
    def identifier(path):
        normalized = os.path.normcase(str(Path(path).resolve()))
        return hashlib.sha256(normalized.encode("utf-8")).hexdigest()[:20]

    def register(self, value):
        if not isinstance(value, str) or not value.strip() or len(value) > 4096 or "\0" in value:
            raise ValueError("请选择已有的项目文件夹")
        candidate = Path(value)
        if not candidate.is_absolute():
            raise ValueError("项目文件夹须为完整路径")
        folder = candidate.resolve(strict=True)
        if not folder.is_dir():
            raise ValueError("项目路径不是文件夹")
        identifier = self.identifier(folder)
        with closing(self._conn()) as db, db:
            db.execute("INSERT OR IGNORE INTO projects(id, path) VALUES (?, ?)", (identifier, str(folder)))
        return {"id": identifier, "name": folder.name or str(folder), "path": str(folder)}

    def get(self, identifier):
        if not isinstance(identifier, str):
            raise ValueError("项目标识无效")
        with closing(self._conn()) as db:
            row = db.execute("SELECT path FROM projects WHERE id = ?", (identifier,)).fetchone()
        if not row:
            raise LookupError("项目尚未添加，请先选择文件夹")
        folder = Path(row[0]).resolve(strict=True)
        if not folder.is_dir():
            raise ValueError("项目文件夹已经不可用，请重新选择")
        return {"id": identifier, "name": folder.name or str(folder), "path": str(folder)}

    def catalog(self, current):
        with closing(self._conn()) as db:
            rows = db.execute("SELECT id, path FROM projects ORDER BY path COLLATE NOCASE").fetchall()
            last = db.execute("SELECT value FROM preferences WHERE key = 'last_project'").fetchone()
        return {"current": self.identifier(current), "last_project": last[0] if last else self.identifier(self.root),
                "projects": [{"id": identifier, "name": Path(path).name or path, "path": path,
                              "available": Path(path).is_dir()} for identifier, path in rows]}

    def select(self, identifier):
        with closing(self._conn()) as db, db:
            db.execute("INSERT INTO preferences(key, value) VALUES ('last_project', ?) "
                       "ON CONFLICT(key) DO UPDATE SET value = excluded.value", (identifier,))

    def bind(self, root, port, refresher=None):
        identifier = self.identifier(root)
        self.services[identifier] = f"http://127.0.0.1:{port}"
        if refresher is not None:
            self.refreshers[identifier] = refresher

    async def open(self, project, create_app, base_profiles):
        from aiohttp import web

        async with self.lock:
            identifier = project["id"]
            if identifier not in self.services:
                app = create_app(project["path"], profiles=base_profiles, warmup=False, project_hub=self)
                runner = web.AppRunner(app, access_log=None)
                try:
                    await runner.setup()
                    site = web.TCPSite(runner, "127.0.0.1", 0)
                    await site.start()
                    port = site._server.sockets[0].getsockname()[1]
                except BaseException:
                    await runner.cleanup()
                    raise
                self.runners.append(runner)
                self.bind(project["path"], port)
            elif refresher := self.refreshers.get(identifier):
                refresher(base_profiles)
            self.select(identifier)
            return {**project, "base_url": self.services[identifier]}

    async def close(self):
        for runner in reversed(self.runners):
            await runner.cleanup()
        self.runners.clear()
        self.services.clear()
        self.refreshers.clear()
