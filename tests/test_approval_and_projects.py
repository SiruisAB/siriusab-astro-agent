import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

from aiohttp.test_utils import TestClient, TestServer
from langchain_core.messages import ToolMessage

from approval_policy import (
    is_read_only_command,
    is_sensitive_path,
    permission_middleware,
    restricted_filesystem_backend,
)
from workspace import create_app


class SensitivePathPolicyTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        (self.root / ".env").write_text("API_KEY=sk-secret-value\n", encoding="utf-8")
        (self.root / ".env.backup").write_text("API_KEY=sk-old-secret\n", encoding="utf-8")
        (self.root / ".env.example").write_text("API_KEY=sk-placeholder\n", encoding="utf-8")
        (self.root / ".workbench").mkdir()
        (self.root / ".workbench" / "settings.json").write_text('{"secret":"sk-in-settings"}', encoding="utf-8")
        (self.root / "sessions.db").write_text("sqlite-dummy", encoding="utf-8")
        (self.root / "notes.txt").write_text("API_KEY_DOC=safe-note\n", encoding="utf-8")

    def test_is_read_only_command_blocks_sensitive_files_and_flag_smuggling(self):
        self.assertTrue(is_read_only_command("cat notes.txt", "bash", self.root))
        self.assertTrue(is_read_only_command("cat .env.example", "bash", self.root))
        self.assertTrue(is_read_only_command("Get-Content notes.txt", "powershell", self.root))

        self.assertFalse(is_read_only_command("cat .env", "bash", self.root))
        self.assertFalse(is_read_only_command("cat .env.backup", "bash", self.root))
        self.assertFalse(is_read_only_command("cat .workbench/settings.json", "bash", self.root))
        self.assertFalse(is_read_only_command("cat sessions.db", "bash", self.root))
        self.assertFalse(is_read_only_command("Get-Content .\\.env", "powershell", self.root))
        self.assertFalse(is_read_only_command("Get-Content -LiteralPath:.env", "powershell", self.root))

    def test_restricted_filesystem_backend_hides_and_blocks_sensitive_paths(self):
        backend = restricted_filesystem_backend(self.root)
        ls_res = backend.ls("/")
        listed = {entry["path"] for entry in (ls_res.entries or [])}
        self.assertIn("/notes.txt", listed)
        self.assertIn("/.env.example", listed)
        self.assertNotIn("/.env", listed)
        self.assertNotIn("/.env.backup", listed)
        self.assertNotIn("/.workbench/", listed)
        self.assertNotIn("/sessions.db", listed)

        self.assertIsNotNone(backend.read("/.env").error)
        self.assertIsNotNone(backend.read("/.workbench/settings.json").error)
        self.assertIsNotNone(backend.write("/.env", "x").error)
        self.assertIsNotNone(backend.edit("/.env", "a", "b").error)
        self.assertIsNone(backend.read("/notes.txt").error)

        grep_res = backend.grep("sk-", "/")
        matched_paths = {m["path"] for m in (grep_res.matches or [])}
        self.assertNotIn("/.env", matched_paths)
        self.assertNotIn("/.env.backup", matched_paths)
        self.assertNotIn("/.workbench/settings.json", matched_paths)

    def test_permission_middleware_blocks_sensitive_fs_calls_in_all_modes(self):
        for mode in ("default", "ask", "read_only"):
            mw = permission_middleware(self.root, mode)
            called = False

            def handler(_req):
                nonlocal called
                called = True
                return ToolMessage(content="ok", tool_call_id="1", name="read_file")

            req = SimpleNamespace(tool_call={"id": "1", "name": "read_file", "args": {"file_path": "/.env"}})
            res = mw.wrap_tool_call(req, handler)
            self.assertEqual(res.status, "error")
            self.assertFalse(called)
            self.assertTrue(is_sensitive_path(self.root, self.root / ".workbench" / "settings.json"))


class MultiProjectSettingsTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.primary_dir = tempfile.TemporaryDirectory()
        self.sub_dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.primary_dir.cleanup)
        self.addCleanup(self.sub_dir.cleanup)
        app = create_app(
            self.primary_dir.name,
            profiles={"default": {"model": "m1", "api_key": "k1", "base_url": "https://api.example/v1"}},
            warmup=False,
        )
        self.client = TestClient(TestServer(app))
        self.addAsyncCleanup(self.client.close)
        await self.client.start_server()
        self.origin = f"http://{self.client.server.host}:{self.client.server.port}"

    async def test_subproject_settings_do_not_report_restart_and_refresh_inherited_profiles(self):
        open_resp = await self.client.post(
            "/api/projects/open",
            headers={"Origin": self.origin},
            json={"path": self.sub_dir.name},
        )
        self.assertEqual(open_resp.status, 200)
        sub_info = await open_resp.json()
        sub_url = sub_info["base_url"].rstrip("/")

        async with self.client.session.get(f"{sub_url}/api/settings") as resp:
            self.assertEqual(resp.status, 200)
            sub_settings = await resp.json()
        self.assertFalse(sub_settings["is_primary_project"])

        save_sub = await self.client.session.post(
            f"{sub_url}/api/settings",
            headers={"Origin": sub_url},
            json={
                "revision": sub_settings["revision"],
                "port": sub_settings["port"],
                "models": sub_settings["models"],
            },
        )
        self.assertEqual(save_sub.status, 200, await save_sub.text())
        saved_sub_json = await save_sub.json()
        self.assertFalse(saved_sub_json["restart_required"])

        # Update primary project with a new model profile
        prim_resp = await self.client.get("/api/settings")
        prim_settings = await prim_resp.json()
        self.assertTrue(prim_settings["is_primary_project"])
        new_models = [*prim_settings["models"], {
            "id": "second", "label": "第二模型", "provider": "Test",
            "model": "m2", "api_key": "k2", "base_url": "https://api.example/v1",
        }]
        save_prim = await self.client.post(
            "/api/settings",
            headers={"Origin": self.origin},
            json={"revision": prim_settings["revision"], "port": prim_settings["port"], "models": new_models},
        )
        self.assertEqual(save_prim.status, 200, await save_prim.text())

        # Re-open subproject: it should refresh inherited profiles from primary project
        reopen = await self.client.post(
            "/api/projects/open",
            headers={"Origin": self.origin},
            json={"id": sub_info["id"]},
        )
        self.assertEqual(reopen.status, 200)
        async with self.client.session.get(f"{sub_url}/api/state?mode=agent") as state_resp:
            self.assertEqual(state_resp.status, 200)
            state = await state_resp.json()
        self.assertIn("second", [p["id"] for p in state["profiles"]])


if __name__ == "__main__":
    unittest.main()
