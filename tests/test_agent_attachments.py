import base64
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from aiohttp import web
from aiohttp.test_utils import TestClient, TestServer
from pypdf import PdfWriter
from pypdf.generic import (
    DecodedStreamObject, DictionaryObject, NameObject,
)

from workspace import ATTACH_MAX_BYTES, _turn_attachments, create_app


PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jR5cAAAAASUVORK5CYII="
)


def sample_pdf():
    writer = PdfWriter()
    page = writer.add_blank_page(width=300, height=200)
    page[NameObject("/Resources")] = DictionaryObject({
        NameObject("/Font"): DictionaryObject({
            NameObject("/F1"): DictionaryObject({
                NameObject("/Type"): NameObject("/Font"),
                NameObject("/Subtype"): NameObject("/Type1"),
                NameObject("/BaseFont"): NameObject("/Helvetica"),
            })
        })
    })
    stream = DecodedStreamObject()
    stream.set_data(b"BT /F1 12 Tf 20 50 Td (APERTURE-PDF-942) Tj ET")
    page[NameObject("/Contents")] = writer._add_object(stream)
    buffer = io.BytesIO()
    writer.write(buffer)
    return buffer.getvalue()


class AgentAttachmentTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.requests = []
        provider = web.Application()

        async def completions(request):
            body = await request.json()
            self.requests.append(body)
            response = web.StreamResponse(headers={"Content-Type": "text/event-stream"})
            await response.prepare(request)
            for delta, finish in [
                ({"role": "assistant", "content": "附件内容已收到。"}, None),
                ({}, "stop"),
            ]:
                chunk = {
                    "id": "attachment-smoke", "object": "chat.completion.chunk",
                    "created": 1760000000, "model": "mock-vision",
                    "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
                }
                await response.write(f"data: {json.dumps(chunk)}\n\n".encode())
            await response.write(b"data: [DONE]\n\n")
            return response

        provider.router.add_post("/v1/chat/completions", completions)
        self.provider = TestServer(provider)
        self.addAsyncCleanup(self.provider.close)
        await self.provider.start_server()
        self.client = TestClient(TestServer(create_app(self.root, profiles={
            "mock": {
                "model": "mock-vision", "api_key": "test-value",
                "base_url": str(self.provider.make_url("/v1")), "api_type": "chat_completions",
            },
        }, warmup=False)))
        self.addAsyncCleanup(self.client.close)
        await self.client.start_server()
        self.origin = f"http://{self.client.server.host}:{self.client.server.port}"

    async def upload(self, name, body, *, origin=None):
        return await self.client.post("/api/attachments", params={"name": name}, headers={
            "Origin": self.origin if origin is None else origin,
            "Content-Type": "application/octet-stream",
        }, data=body)

    async def test_agent_receives_pdf_text_image_and_csv_and_history_stays_small(self):
        refs = []
        for name, content in {
            "观测报告.pdf": sample_pdf(), "星图.png": PNG, "测光.csv": b"band,flux\nV,12.345-cell",
        }.items():
            response = await self.upload(name, content)
            self.assertEqual(response.status, 201, await response.text())
            value = await response.json()
            self.assertEqual(value["size"], len(content))
            refs.append(value["path"])
        self.assertEqual(self.requests, [], "uploading must not contact the model")
        with patch.dict(os.environ, {"PDF_MODE_MOCK": "text", "SANDBOX_MODE_MOCK": "1"}):
            async with self.client.ws_connect("/api/run", origin=self.origin) as socket:
                await socket.send_json({"mode": "agent", "profile": "mock", "text": "", "attachments": refs})
                events = [message.json() async for message in socket]
        self.assertIn("done", [event["kind"] for event in events], events)
        self.assertFalse(any(event["kind"] == "error" for event in events), events)
        body = self.requests[0]
        human = next(message for message in body["messages"] if message["role"] == "user")
        blocks = human["content"]
        text = "\n".join(block.get("text", "") for block in blocks)
        self.assertIn("请分析这些附件", text)
        self.assertIn("APERTURE-PDF-942", text)
        self.assertIn("V,12.345-cell", text)
        self.assertEqual(
            [block["image_url"]["url"] for block in blocks if block["type"] == "image_url"],
            ["data:image/png;base64," + base64.b64encode(PNG).decode()],
        )
        sid = next(event["id"] for event in events if event["kind"] == "session")
        response = await self.client.get(f"/api/sessions/{sid}?mode=agent")
        history = await response.json()
        self.assertIn("观测报告.pdf", history[0]["text"])
        self.assertIn("星图.png", history[0]["text"])
        self.assertNotIn("APERTURE-PDF-942", history[0]["text"])
        self.assertNotIn("data:image", str(history))

    async def test_rejects_bad_origins_names_types_limits_and_cross_project_refs(self):
        self.assertEqual((await self.upload("sample.txt", b"x", origin="http://example.invalid")).status, 403)
        for name in ("../x.txt", r"dir\x.txt", ".env", "AUX.txt", "file.exe", "file.txt:foo"):
            with self.subTest(name=name):
                self.assertEqual((await self.upload(name, b"x")).status, 400)
        self.assertEqual((await self.upload("empty.txt", b"")).status, 400)
        self.assertEqual((await self.upload("big.txt", io.BytesIO(b"x" * (ATTACH_MAX_BYTES + 1)))).status, 400)
        cache = self.root / ".workbench" / "attachments"
        previous = list(cache.iterdir())

        async def oversized_stream():
            chunk = b"x" * (1024 * 1024)
            for _ in range(ATTACH_MAX_BYTES // len(chunk) + 1):
                yield chunk

        self.assertEqual((await self.upload("stream.txt", oversized_stream())).status, 400)
        self.assertEqual(list(cache.iterdir()), previous, "rejected uploads should not leave partial copies")
        value = await (await self.upload("same.txt", b"first")).json()
        copy = await (await self.upload("same.txt", b"second")).json()
        self.assertNotEqual(value["path"], copy["path"])
        path = Path(_turn_attachments(self.root, [value["path"]], "agent", False)[0])
        self.assertEqual(path.read_bytes(), b"first")
        with tempfile.TemporaryDirectory() as other:
            with self.assertRaises(ValueError):
                _turn_attachments(Path(other).resolve(), [value["path"]], "agent", False)
        for mode, resume in (("research", False), ("agent", True)):
            with self.assertRaises(ValueError):
                _turn_attachments(self.root, [value["path"]], mode, resume)
        with self.assertRaises(ValueError):
            _turn_attachments(self.root, ["@upload/" + "a" * 32 + "/../same.txt"], "agent", False)
        files = await (await self.client.get("/api/files")).json()
        self.assertNotIn("attachments", [item["name"] for item in files])


if __name__ == "__main__":
    unittest.main()
