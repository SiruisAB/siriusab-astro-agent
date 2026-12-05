"""Tests for web_browser DOM extraction, background tab rAF throttling fix, and collect recovery."""

from __future__ import annotations

import asyncio
import json
import os
import socket
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from aiohttp import web
from aiohttp.test_utils import TestClient, TestServer

import browser_env
import web_browser
from web_advisor import WebAdvisorStore, WebAdvisors
from workbench_settings import WorkbenchSettings
from workspace import create_app


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


GEMINI_MOCK_HTML = """<!doctype html>
<html>
<head><meta charset="utf-8"><title>Gemini Mock</title></head>
<body>
  <div id="history"></div>
  <div class="input-area">
    <rich-textarea>
      <div class="ql-editor" contenteditable="true" role="textbox"></div>
    </rich-textarea>
    <button class="send-button" aria-label="发送消息">Send</button>
  </div>
<script>
const editor = document.querySelector('.ql-editor');
const sendBtn = document.querySelector('button.send-button');
const history = document.getElementById('history');
let busy = false;
sendBtn.onclick = () => {
  if (busy) return;
  const promptText = editor.innerText.trim();
  if (!promptText) return;
  busy = true;
  editor.innerHTML = '';
  const uq = document.createElement('user-query');
  uq.textContent = promptText;
  history.appendChild(uq);

  sendBtn.classList.add('stop');
  sendBtn.setAttribute('aria-label', '停止回答');

  const mr = document.createElement('model-response');
  const thoughts = document.createElement('model-thoughts');
  const thoughtMd = document.createElement('div');
  thoughtMd.className = 'markdown';
  thoughtMd.textContent = 'INTERNAL_THOUGHT_MUST_BE_IGNORED';
  thoughts.appendChild(thoughtMd);
  mr.appendChild(thoughts);

  const rc = document.createElement('response-container');
  const mc1 = document.createElement('message-content');
  mc1.className = 'model-response-text';
  rc.appendChild(mc1);
  mr.appendChild(rc);
  history.appendChild(mr);

  const chunks = [
    '中子星核心的极端致密环境（低温、',
    '高重子数密度）下，可能发生核物质到夸克物质的退禁闭相变。',
    '结合 NICER 与 GW170817 约束，一阶相变与平滑过渡模型均可产生不同的 M-R 特征。'
  ];
  let idx = 0;
  function step() {
    mc1.textContent += chunks[idx++];
    if (idx < chunks.length) {
      requestAnimationFrame(step);
    } else {
      const actions = document.createElement('message-actions');
      const copyBtnWrap = document.createElement('copy-button');
      const copyBtn = document.createElement('button');
      copyBtn.setAttribute('aria-label', '复制');
      copyBtn.setAttribute('data-test-id', 'copy-button');
      copyBtn.textContent = 'Copy';
      copyBtnWrap.appendChild(copyBtn);
      actions.appendChild(copyBtnWrap);
      mr.appendChild(actions);

      sendBtn.classList.remove('stop');
      sendBtn.setAttribute('aria-label', '发送消息');
      busy = false;
    }
  }
  requestAnimationFrame(step);
};
</script>
</body>
</html>
"""


class WebBrowserHelperTests(unittest.TestCase):
    def test_input_matches_normalizes_crlf_nbsp_and_single_trailing_newline(self):
        self.assertTrue(web_browser._input_matches("a\r\nb\u00a0c\n", "a\nb c"))
        self.assertTrue(web_browser._input_matches("hello\n", "hello"))
        self.assertFalse(web_browser._input_matches("hello\n\nextra", "hello"))
        self.assertFalse(web_browser._input_matches("different", "hello"))


class WebAdvisorCollectEndpointTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        (self.root / ".workbench").mkdir()
        app = create_app(self.root, profiles={}, warmup=False)
        self.server = TestServer(app)
        await self.server.start_server()
        self.client = TestClient(self.server)
        await self.client.start_server()
        self.addAsyncCleanup(self.client.close)
        self.addAsyncCleanup(self.server.close)

    async def test_collect_endpoint_saves_answer_and_releases_lease(self):
        # Create a session first
        state_resp = await self.client.get("/api/state?mode=agent")
        self.assertEqual(state_resp.status, 200)
        sessions_resp = await self.client.post(
            "/api/sessions/new",
            json={"mode": "agent"},
            headers={"Origin": f"http://{self.server.host}:{self.server.port}"},
        ) if False else None
        from chatstore import ChatStore
        sid = ChatStore(self.root / ".workbench" / "agent.db").create_session("advisor test")
        store = WebAdvisorStore(self.root)
        cfg = {
            "enabled": True,
            "cdp_endpoint": "http://127.0.0.1:9222",
            "dedicated_profile": True,
            "providers": ["gemini"],
            "timeout": 180,
            "browser_type": "dedicated",
            "proxy_mode": "system",
            "proxy_url": "",
            "fingerprint_proxy_confirmed": False,
        }
        job = store.prepare(
            "agent",
            sid,
            "run1",
            "call1",
            {"provider": "gemini", "task": "test q", "source_files": []},
            lambda: {
                "body": "test q",
                "sources": [],
                "config": cfg,
                "target": "https://gemini.google.com/app",
                "body_sha256": "abc",
            },
        )
        store.phase(job, "approved")
        assert store.try_start(job)
        store.phase(job, "sending")
        store.browser_note(job, target_id="TAB_123", url="https://gemini.google.com/app/xyz")
        store.phase(job, "sent")
        store.partial_answer(job, "中子星核心")
        store.finish(
            job,
            {
                "job_id": job["job_id"],
                "provider": "gemini",
                "status": "uncertain",
                "message": "timeout",
                "browser": {"target_id": "TAB_123", "url": "https://gemini.google.com/app/xyz"},
            },
        )
        origin = f"http://{self.server.host}:{self.server.port}"
        with patch("workbench_routes.memory_routes.collect_job", return_value={"answer": "完整物理回答 sk-secret-token-value-12345", "url": "https://gemini.google.com/app/xyz"}):
            resp = await self.client.post(
                f"/api/sessions/{sid}/web-advisors/{job['job_id']}/collect?mode=agent",
                json={"confirmed": True},
                headers={"Origin": origin},
            )
            self.assertEqual(resp.status, 200)
            body = await resp.json()
        self.assertEqual(body["status"], "collected")
        updated = body["job"]
        self.assertEqual(updated["status"], "resolved")
        self.assertIn("完整物理回答", updated["report"]["answer"])
        self.assertNotIn("sk-secret-token-value-12345", updated["report"]["answer"])
        self.assertTrue(updated["report"]["user_collected"])
        # Lease was released so try_start on a second job now succeeds
        job2 = store.prepare(
            "agent",
            sid,
            "run2",
            "call2",
            {"provider": "gemini", "task": "next q", "source_files": []},
            lambda: {
                "body": "next q",
                "sources": [],
                "config": cfg,
                "target": "https://gemini.google.com/app",
                "body_sha256": "def",
            },
        )
        store.phase(job2, "approved")
        self.assertTrue(store.try_start(job2))

    async def test_collect_endpoint_rejects_missing_confirm_and_bad_origin(self):
        r_bad_origin = await self.client.post(
            "/api/sessions/s1/web-advisors/j1/collect?mode=agent",
            json={"confirmed": True},
            headers={"Origin": "https://evil.example"},
        )
        self.assertEqual(r_bad_origin.status, 403)
        from chatstore import ChatStore
        sid = ChatStore(self.root / ".workbench" / "agent.db").create_session("confirm check")
        origin = f"http://{self.server.host}:{self.server.port}"
        r_no_confirm = await self.client.post(
            f"/api/sessions/{sid}/web-advisors/missing/collect?mode=agent",
            json={"confirmed": False},
            headers={"Origin": origin},
        )
        self.assertEqual(r_no_confirm.status, 400)

    async def test_cross_session_locks_endpoint_fast_fail_and_global_resolve(self):
        from chatstore import ChatStore
        import time

        store = WebAdvisorStore(self.root)
        chat_db = ChatStore(self.root / ".workbench" / "agent.db")
        sid_a = chat_db.create_session("session A")
        sid_b = chat_db.create_session("session B")
        cfg = {
            "enabled": True,
            "cdp_endpoint": "http://127.0.0.1:59992",
            "dedicated_profile": True,
            "providers": ["gemini"],
            "timeout": 180,
            "browser_type": "dedicated",
            "proxy_mode": "system",
            "proxy_url": "",
            "fingerprint_proxy_confirmed": False,
        }
        settings = WorkbenchSettings(self.root)
        cur = settings.load()
        cur["web_advisor"] = {**cur["web_advisor"], **cfg}
        settings.save(cur, cur["revision"])

        job_a = store.prepare(
            "agent", sid_a, "rA", "cA",
            {"provider": "gemini", "task": "qA", "source_files": []},
            lambda: {"body": "qA", "sources": [], "config": cfg, "target": "https://gemini.google.com/app", "body_sha256": "hA"},
        )
        store.phase(job_a, "approved")
        assert store.try_start(job_a)
        store.phase(job_a, "sending")
        store.browser_note(job_a, target_id="TAB_A", url="https://gemini.google.com/app/convA")
        store.finish(job_a, {
            "job_id": job_a["job_id"], "provider": "gemini", "status": "uncertain",
            "message": "timeout", "browser": {"target_id": "TAB_A", "url": "https://gemini.google.com/app/convA"},
        })

        # 1. Session B must see the lock via /api/web-advisors/locks even though job_a belongs to sid_a
        locks_resp = await self.client.get("/api/web-advisors/locks")
        self.assertEqual(locks_resp.status, 200)
        locks = await locks_resp.json()
        self.assertEqual(len(locks), 1)
        self.assertEqual(locks[0]["job_id"], job_a["job_id"])
        self.assertEqual(locks[0]["sid"], sid_a)

        # 2. Executing job_b must fail fast (< 2s, not 15s wait) and surface blocking job details
        job_b = store.prepare(
            "agent", sid_b, "rB", "cB",
            {"provider": "gemini", "task": "qB", "source_files": []},
            lambda: {"body": "qB", "sources": [], "config": cfg, "target": "https://gemini.google.com/app", "body_sha256": "hB"},
        )
        store.phase(job_b, "approved")
        t0 = time.monotonic()
        rep_b = await asyncio.to_thread(WebAdvisors(self.root).execute, job_b)
        self.assertLess(time.monotonic() - t0, 3.0)
        self.assertEqual(rep_b["status"], "busy")
        self.assertEqual(rep_b["blocking_job_id"], job_a["job_id"])
        self.assertIn(job_a["job_id"], rep_b["message"])

        # 3. Unlock globally via /api/web-advisors/{jid}/resolve
        origin = f"http://{self.server.host}:{self.server.port}"
        res = await self.client.post(
            f"/api/web-advisors/{job_a['job_id']}/resolve",
            json={"verified": True},
            headers={"Origin": origin},
        )
        self.assertEqual(res.status, 200)
        locks_after = await (await self.client.get("/api/web-advisors/locks")).json()
        self.assertEqual(locks_after, [])

        # 4. When CDP is not running, execute reports clear not_sent guidance
        async def fail_cdp(*_a, **_kw):
            raise ConnectionError("CDP 服务不可用")

        job_c = store.prepare(
            "agent", sid_b, "rC", "cC",
            {"provider": "gemini", "task": "qC", "source_files": []},
            lambda: {"body": "qC", "sources": [], "config": cfg, "target": "https://gemini.google.com/app", "body_sha256": "hC"},
        )
        store.phase(job_c, "approved")
        rep_c = await asyncio.to_thread(WebAdvisors(self.root, adapter=fail_cdp).execute, job_c)
        self.assertEqual(rep_c["status"], "not_sent")
        self.assertIn("打开专用登录窗口", rep_c["message"])

    async def test_dedicated_auto_launch_respects_cdp_state_and_browser_type(self):
        from chatstore import ChatStore

        store = WebAdvisorStore(self.root)
        sid = ChatStore(self.root / ".workbench" / "agent.db").create_session("auto launch")
        offline_endpoint = f"http://127.0.0.1:{_free_port()}"
        base_cfg = {
            "enabled": True,
            "cdp_endpoint": offline_endpoint,
            "dedicated_profile": True,
            "providers": ["gemini"],
            "timeout": 180,
            "browser_type": "dedicated",
            "proxy_mode": "system",
            "proxy_url": "",
            "fingerprint_proxy_confirmed": False,
        }
        settings = WorkbenchSettings(self.root)
        cur = settings.load()
        cur["web_advisor"] = {**cur["web_advisor"], **base_cfg}
        settings.save(cur, cur["revision"])

        # 1. Offline dedicated CDP -> auto-launches once, then runs consult
        launches = []
        events = []

        async def ok_launcher(_root, cfg):
            launches.append(cfg["cdp_endpoint"])
            return {"status": "opened", "connected": True, "message": "ok"}

        async def ok_adapter(_prov, _payload, phase, _cancelled):
            phase("sending")
            phase("sent")
            return {"answer": "引力红移完整回答", "url": "https://gemini.google.com/app/ok1"}

        job_1 = store.prepare(
            "agent", sid, "r1", "c1",
            {"provider": "gemini", "task": "q1", "source_files": []},
            lambda: {"body": "q1", "sources": [], "config": base_cfg, "target": "https://gemini.google.com/app", "body_sha256": "h1"},
        )
        store.phase(job_1, "approved")
        rep_1 = await asyncio.to_thread(
            WebAdvisors(
                self.root,
                on_event=lambda e: events.append(e["phase"]),
                adapter=ok_adapter,
                browser_launcher=ok_launcher,
            ).execute,
            job_1,
        )
        self.assertEqual(rep_1["status"], "complete")
        self.assertEqual(launches, [offline_endpoint])
        self.assertIn("launching_browser", events)

        # 2. Failed auto-launch marks not_sent (not uncertain) and releases lock
        async def fail_launcher(_root, _cfg):
            return {"status": "not_opened", "connected": False, "message": "指定的本机代理未监听"}

        job_2 = store.prepare(
            "agent", sid, "r2", "c2",
            {"provider": "gemini", "task": "q2", "source_files": []},
            lambda: {"body": "q2", "sources": [], "config": base_cfg, "target": "https://gemini.google.com/app", "body_sha256": "h2"},
        )
        store.phase(job_2, "approved")
        rep_2 = await asyncio.to_thread(
            WebAdvisors(self.root, adapter=ok_adapter, browser_launcher=fail_launcher).execute,
            job_2,
        )
        self.assertEqual(rep_2["status"], "not_sent")
        self.assertIn("指定的本机代理未监听", rep_2["message"])
        locks = await (await self.client.get("/api/web-advisors/locks")).json()
        self.assertEqual(locks, [])

        # 3. Already-online CDP skips browser_launcher completely
        fake_cdp = web.Application()

        async def handle_version(req):
            return web.json_response(
                {
                    "Browser": "Chrome/158",
                    "webSocketDebuggerUrl": f"ws://{req.host}/devtools/browser/test",
                }
            )

        fake_cdp.router.add_get("/json/version", handle_version)
        cdp_server = TestServer(fake_cdp, host="127.0.0.1")
        await cdp_server.start_server()
        self.addAsyncCleanup(cdp_server.close)
        online_cfg = {**base_cfg, "cdp_endpoint": f"http://127.0.0.1:{cdp_server.port}"}
        cur = settings.load()
        cur["web_advisor"] = {**cur["web_advisor"], **online_cfg}
        settings.save(cur, cur["revision"])
        launches.clear()
        job_3 = store.prepare(
            "agent", sid, "r3", "c3",
            {"provider": "gemini", "task": "q3", "source_files": []},
            lambda: {"body": "q3", "sources": [], "config": online_cfg, "target": "https://gemini.google.com/app", "body_sha256": "h3"},
        )
        store.phase(job_3, "approved")
        rep_3 = await asyncio.to_thread(
            WebAdvisors(self.root, adapter=ok_adapter, browser_launcher=ok_launcher).execute,
            job_3,
        )
        self.assertEqual(rep_3["status"], "complete")
        self.assertEqual(launches, [])

        # 4. Fingerprint mode NEVER auto-launches
        fp_cfg = {
            **base_cfg,
            "browser_type": "fingerprint",
            "fingerprint_proxy_confirmed": True,
        }
        cur = settings.load()
        cur["web_advisor"] = {**cur["web_advisor"], **fp_cfg}
        settings.save(cur, cur["revision"])
        launches.clear()
        job_4 = store.prepare(
            "agent", sid, "r4", "c4",
            {"provider": "gemini", "task": "q4", "source_files": []},
            lambda: {"body": "q4", "sources": [], "config": fp_cfg, "target": "https://gemini.google.com/app", "body_sha256": "h4"},
        )
        store.phase(job_4, "approved")

        async def fp_fail(*_a, **_kw):
            raise ConnectionError("CDP unavailable")

        rep_4 = await asyncio.to_thread(
            WebAdvisors(self.root, adapter=fp_fail, browser_launcher=ok_launcher).execute,
            job_4,
        )
        self.assertEqual(rep_4["status"], "not_sent")
        self.assertEqual(launches, [])


class RealChromiumGeminiMockTests(unittest.IsolatedAsyncioTestCase):
    async def test_live_chromium_raf_gemini_mock_ignores_thoughts_and_reads_full_reply(self):
        browser_exe = browser_env.resolve(Path(__file__).resolve().parents[1])
        if not browser_exe:
            self.skipTest("No local Chromium/Edge binary available")

        async def handle_app(_request):
            return web.Response(text=GEMINI_MOCK_HTML, content_type="text/html")

        app = web.Application()
        app.router.add_get("/app", handle_app)
        mock_site = TestServer(app, host="127.0.0.1")
        await mock_site.start_server()
        self.addAsyncCleanup(mock_site.close)

        cdp_port = _free_port()
        with tempfile.TemporaryDirectory() as profile_dir:
            proc = subprocess.Popen(
                [
                    browser_exe,
                    "--headless=new",
                    "--no-first-run",
                    "--no-default-browser-check",
                    f"--remote-debugging-port={cdp_port}",
                    "--remote-debugging-address=127.0.0.1",
                    f"--user-data-dir={profile_dir}",
                    "--disable-background-timer-throttling",
                    "--disable-backgrounding-occluded-windows",
                    "--disable-renderer-backgrounding",
                    "about:blank",
                ],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            try:
                from urllib.parse import urlsplit
                mock_base = str(mock_site.make_url("/app")).rstrip("/")
                parsed_host = urlsplit(mock_base).hostname
                # Wait briefly for CDP readiness
                deadline = asyncio.get_running_loop().time() + 10
                while True:
                    try:
                        import aiohttp
                        async with aiohttp.ClientSession(trust_env=False) as http:
                            async with http.get(f"http://127.0.0.1:{cdp_port}/json/version", timeout=aiohttp.ClientTimeout(total=1)) as r:
                                if r.status == 200:
                                    break
                    except Exception:
                        if asyncio.get_running_loop().time() >= deadline:
                            raise
                        await asyncio.sleep(0.2)

                phases = []
                def on_phase(name, **kw):
                    phases.append(name)

                def local_page_url(value, provider):
                    from urllib.parse import urlsplit
                    p = urlsplit(value)
                    assert p.hostname == parsed_host
                    return value

                with (
                    patch.dict(web_browser.START_URLS, {"gemini": mock_base}),
                    patch.dict(web_browser.HOSTS, {"gemini": parsed_host}),
                    patch.dict(web_browser.NEW_CHAT_PATHS, {"gemini": {"/app"}}),
                    patch("web_browser.page_url", side_effect=local_page_url),
                ):
                    orig_action = web_browser.action_script
                    with patch(
                        "web_browser.action_script",
                        side_effect=lambda prov, act: orig_action(prov, act).replace(
                            f'"https://{parsed_host}"',
                            f'"http://{parsed_host}:{mock_site.port}"',
                        ),
                    ):
                        result = await web_browser.consult(
                            "gemini",
                            {
                                "body": "请简述中子星相变。",
                                "config": {"cdp_endpoint": f"http://127.0.0.1:{cdp_port}", "timeout": 20},
                            },
                            on_phase,
                            lambda: False,
                        )
                self.assertIn("sent", phases)
                self.assertIn("中子星核心的极端致密环境（低温、", result["answer"])
                self.assertIn("NICER 与 GW170817 约束", result["answer"])
                self.assertNotIn("INTERNAL_THOUGHT_MUST_BE_IGNORED", result["answer"])
            finally:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
