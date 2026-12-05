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
from web_advisor import WebAdvisorStore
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
