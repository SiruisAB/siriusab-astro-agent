"""Security regression, audit log, doctor diagnostics, API contract, and research skill tests."""

from __future__ import annotations

import json
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

from aiohttp.test_utils import TestClient, TestServer

from approval_policy import interrupt_config, is_read_only_command, is_sensitive_path
from audit_log import AuditLog
from contracts import CONTRACT_PATH, HealthResponse, build_api_schema
from doctor import run_doctor
from skill_store import SkillStore
from storage_base import atomic_write_json, connect_sqlite
from tools import get_tools, ssh_read
from workspace import create_app


class AuditAndContractTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        (self.root / ".workbench").mkdir()

    def test_audit_log_redacts_secrets_and_generates_rollback_hints(self):
        audit = AuditLog(self.root)
        secret = "custom-test-token-12345"
        detected_secret = "sk-very-secret-test-token-12345"
        entry = audit.record(
            category="shell",
            action="run_powershell",
            target=f"rm -Force important.py # {secret}",
            summary=f"command included {detected_secret}",
            outcome="approved",
            mode="code",
            session_id="s1",
            secrets=[secret],
        )
        self.assertNotIn(secret, entry["target"])
        self.assertNotIn(detected_secret, entry["summary"])
        self.assertIn("回滚", entry["rollback_hint"])

        sftp_entry = audit.record(
            category="sftp",
            action="sftp_delete",
            target="/scratch/run_01.fits",
            outcome="executed",
        )
        self.assertIn("删除", sftp_entry["rollback_hint"])
        recent = audit.recent(limit=10)
        self.assertEqual([item["action"] for item in recent], ["sftp_delete", "run_powershell"])

    def test_storage_base_wal_busy_timeout_and_atomic_json(self):
        db_path = self.root / ".workbench" / "test.db"
        with closing(connect_sqlite(db_path)) as db:
            mode = db.execute("PRAGMA journal_mode").fetchone()[0]
            busy = db.execute("PRAGMA busy_timeout").fetchone()[0]
        self.assertEqual(str(mode).lower(), "wal")
        self.assertEqual(int(busy), 5000)

        cfg = self.root / ".workbench" / "sample.json"
        atomic_write_json(cfg, {"ok": True, "count": 2})
        self.assertEqual(json.loads(cfg.read_text("utf-8")), {"ok": True, "count": 2})

    def test_doctor_reports_healthy_workspace_and_checks_schema(self):
        with closing(connect_sqlite(self.root / ".workbench" / "chat.db")) as db:
            db.execute("CREATE TABLE IF NOT EXISTS t (id INTEGER PRIMARY KEY)")
            db.commit()
        report = run_doctor(self.root, port=59991, probe_endpoints=False)
        self.assertTrue(report["ok"])
        names = {c["name"] for c in report["checks"]}
        self.assertIn("sqlite:chat.db", names)
        self.assertIn("python_dependencies", names)

    def test_contract_schema_matches_saved_file(self):
        generated = build_api_schema()
        saved = json.loads(CONTRACT_PATH.read_text("utf-8"))
        self.assertEqual(generated, saved)
        health = HealthResponse(workspace=str(self.root), revision="r1", source_revision="s1")
        self.assertEqual(health.primary_frontend, "rust-native")

    def test_skill_catalog_includes_astronomy_research_skills_and_skips_shared(self):
        repo_root = Path(__file__).resolve().parents[1]
        cat = SkillStore(repo_root).catalog()
        names = {row["name"] for row in cat["skills"]}
        self.assertNotIn("_shared", names)
        for expected in (
            "remote-compute-monitor",
            "scientific-data-viz",
            "academic-latex-writing",
            "literature-reproduction",
        ):
            self.assertIn(expected, names)
        self.assertEqual(cat["warnings"], [])


class SecurityRegressionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()

    def test_ssh_read_blocks_option_injection_and_invalid_operations(self):
        self.assertIn("有效的别名", ssh_read.invoke({"host": "-oProxyCommand=calc.exe", "path": ".", "operation": "list"}))
        self.assertIn("无效的远程路径", ssh_read.invoke({"host": "cluster", "path": "/tmp/\x00bad", "operation": "list"}))
        self.assertIn("仅支持", ssh_read.invoke({"host": "cluster", "path": ".", "operation": "rm"}))

    def test_tool_subsets_exclude_shell_for_query_and_research_and_interrupts_cover_shell(self):
        query_names = {t.name for t in get_tools("query")}
        research_names = {t.name for t in get_tools("research")}
        all_names = {t.name for t in get_tools("all")}
        self.assertFalse({"run_powershell", "run_bash", "ssh_read"} & query_names)
        self.assertFalse({"run_powershell", "run_bash"} & research_names)
        self.assertTrue({"run_powershell", "run_bash"}.issubset(all_names))

        default_cfg = interrupt_config(self.root, "default")
        self.assertIn("run_powershell", default_cfg)
        ask_cfg = interrupt_config(self.root, "ask", {"run_powershell", "run_bash", "ask_user"})
        self.assertIn("run_powershell", ask_cfg)
        self.assertNotIn("ask_user", ask_cfg)
        self.assertEqual(interrupt_config(self.root, "read_only"), {})

    def test_sensitive_paths_and_read_only_shell_guards(self):
        (self.root / ".env").write_text("KEY=abc\n", encoding="utf-8")
        (self.root / ".workbench").mkdir()
        (self.root / ".workbench" / "ssh.json").write_text("{}", encoding="utf-8")
        self.assertTrue(is_sensitive_path(".env", self.root))
        self.assertTrue(is_sensitive_path(".workbench/ssh.json", self.root))
        self.assertFalse(is_read_only_command("cat .env", "bash", self.root))
        self.assertFalse(is_read_only_command("powershell -Command 'rm -rf .'", "powershell", self.root))


class WorkbenchSecurityHttpTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        app = create_app(self.root, profiles={}, warmup=False)
        self.server = TestServer(app)
        await self.server.start_server()
        self.client = TestClient(self.server)
        await self.client.start_server()
        self.addAsyncCleanup(self.client.close)
        self.addAsyncCleanup(self.server.close)

    async def test_health_schema_audit_and_origin_enforcement(self):
        r_health = await self.client.get("/health")
        self.assertEqual(r_health.status, 200)
        health = await r_health.json()
        self.assertTrue(health["ok"])
        self.assertEqual(health["primary_frontend"], "rust-native")
        client_health = await self.client.get("/api/health")
        self.assertIn("native_workbench_v1", (await client_health.json())["capabilities"])
        for path in ("/", "/ui/index.html"):
            self.assertEqual((await self.client.get(path)).status, 404)

        r_schema = await self.client.get("/api/schema")
        self.assertEqual(r_schema.status, 200)
        schema = await r_schema.json()
        self.assertIn("HealthResponse", schema.get("$defs", {}))

        # Cross-origin POST must be blocked by _local_only middleware
        r_csrf = await self.client.post(
            "/api/ssh/profiles",
            json={"name": "evil"},
            headers={"Origin": "https://evil.example"},
        )
        self.assertEqual(r_csrf.status, 403)

        AuditLog(self.root).record(category="shell", action="test_cmd", target="echo 1", outcome="approved")
        r_audit = await self.client.get("/api/audit?limit=10")
        self.assertEqual(r_audit.status, 200)
        audit_payload = await r_audit.json()
        self.assertEqual(audit_payload["count"], 1)
        self.assertEqual(audit_payload["items"][0]["action"], "test_cmd")
