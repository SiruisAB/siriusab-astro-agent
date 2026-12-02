import tempfile
import unittest

from aiohttp import web
from aiohttp.test_utils import TestClient, TestServer

from workspace import create_app


class ModelDiscoveryTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.received_auth = []
        self.provider_status = 200
        self.provider_payload = {"data": [{"id": "glm-5.3-flash"}, {"id": "glm-5.3-plus"}]}
        provider = web.Application()

        async def list_models(request):
            self.received_auth.append(request.headers.get("Authorization"))
            return web.json_response(self.provider_payload, status=self.provider_status)

        provider.router.add_get("/v1/models", list_models)
        self.provider_server = TestServer(provider)
        await self.provider_server.start_server()
        self.temp = tempfile.TemporaryDirectory()
        base_url = str(self.provider_server.make_url("/v1")).rstrip("/")
        app = create_app(self.temp.name, profiles={
            "xiaoxuesheng": {
                "model": "glm-5.3-flash",
                "label": "小学生",
                "provider": "xiaoxuesheng",
                "api_key": "test-only-secret",
                "base_url": base_url,
            }
        }, warmup=False)
        self.app_server = TestServer(app)
        await self.app_server.start_server()
        self.client = TestClient(self.app_server)
        await self.client.start_server()

    async def asyncTearDown(self):
        await self.client.close()
        await self.app_server.close()
        await self.provider_server.close()
        self.temp.cleanup()

    async def test_discovers_compatible_models_without_returning_the_key(self):
        origin = f"http://{self.app_server.host}:{self.app_server.port}"
        response = await self.client.post(
            "/api/models/discover",
            headers={"Origin": origin},
            json={
                "profile_id": "xiaoxuesheng",
                "provider": "xiaoxuesheng",
                "base_url": str(self.provider_server.make_url("/v1")).rstrip("/"),
                "api_type": "chat_completions",
                "api_key": "",
                "no_key": False,
            },
        )

        self.assertEqual(response.status, 200)
        result = await response.json()
        self.assertEqual([item["id"] for item in result["models"]], ["glm-5.3-flash", "glm-5.3-plus"])
        self.assertEqual(self.received_auth, ["Bearer test-only-secret"])
        self.assertNotIn("test-only-secret", str(result))

    async def test_provider_errors_are_sanitized(self):
        self.provider_status = 401
        self.provider_payload = {"error": "test-only-secret is invalid"}
        origin = f"http://{self.app_server.host}:{self.app_server.port}"

        response = await self.client.post(
            "/api/models/discover",
            headers={"Origin": origin},
            json={"profile_id": "xiaoxuesheng", "provider": "xiaoxuesheng"},
        )

        self.assertEqual(response.status, 400)
        message = await response.text()
        self.assertIn("HTTP 401", message)
        self.assertNotIn("test-only-secret", message)

    async def test_empty_model_directory_is_reported_without_leaking_provider_body(self):
        self.provider_payload = {"error": "private upstream detail", "data": []}
        origin = f"http://{self.app_server.host}:{self.app_server.port}"

        response = await self.client.post(
            "/api/models/discover",
            headers={"Origin": origin},
            json={"profile_id": "xiaoxuesheng", "provider": "xiaoxuesheng"},
        )

        self.assertEqual(response.status, 400)
        message = await response.text()
        self.assertIn("没有返回可用模型 ID", message)
        self.assertNotIn("private upstream detail", message)


if __name__ == "__main__":
    unittest.main()
