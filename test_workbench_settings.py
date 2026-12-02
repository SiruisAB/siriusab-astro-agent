import tempfile
import unittest

from workbench_settings import WorkbenchSettings


class WorkbenchProviderSettingsTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.settings = WorkbenchSettings(self.temp.name)
        self.base = {
            "default": {"model": "provider-chat", "api_key": "test-key", "base_url": "https://api.example/v1"}
        }

    def tearDown(self):
        self.temp.cleanup()

    def payload(self, models):
        return {"revision": self.settings.load()["revision"], "port": 8765, "models": models}

    def test_multiple_models_keep_provider_and_reasoning_capabilities(self):
        prepared = self.settings.prepare(self.payload([
            {"id": "default", "label": "聊天", "provider": "测试供应商", "model": "provider-chat",
             "base_url": "https://api.example/v1", "api_key": "test-key",
             "reasoning_efforts": ["low", "high", "xhigh", "max", "ultra"]},
            {"id": "analysis", "label": "推理", "provider": "测试供应商", "model": "provider-reasoner",
             "base_url": "https://api.example/v1", "reasoning_efforts": ["low", "high", "xhigh", "max", "ultra"]},
        ]), self.base)

        public = self.settings.public(self.base, prepared)
        self.assertEqual([row["provider"] for row in public["models"]], ["测试供应商", "测试供应商"])
        self.assertEqual(public["models"][1]["reasoning_efforts"], ["low", "high", "xhigh", "max", "ultra"])
        self.assertEqual(prepared["models"]["analysis"]["api_key"], "test-key")

    def test_qwen_only_accepts_supported_reasoning_efforts(self):
        payload = self.payload([{
            "id": "default", "label": "Qwen", "provider": "示例", "model": "qwen3.8-27b-coder390",
            "api_key": "test-key", "reasoning_efforts": ["none", "high"],
        }])
        with self.assertRaisesRegex(ValueError, "Qwen"):
            self.settings.prepare(payload, self.base)

    def test_legacy_levels_are_migrated_and_disabled_level_is_not_a_capability(self):
        prepared = self.settings.prepare(self.payload([{
            "id": "default", "label": "模型", "provider": "测试", "model": "provider-chat",
            "api_key": "test-key", "reasoning_efforts": ["none", "minimal", "medium", "xhigh"],
        }]), self.base)

        self.assertEqual(prepared["models"]["default"]["reasoning_efforts"], ["low", "high", "xhigh"])

    def test_unknown_reasoning_level_is_rejected(self):
        payload = self.payload([{
            "id": "default", "label": "模型", "provider": "测试", "model": "provider-chat",
            "api_key": "test-key", "reasoning_efforts": ["extreme"],
        }])

        with self.assertRaisesRegex(ValueError, "low、high、xhigh、max、ultra"):
            self.settings.prepare(payload, self.base)

    def test_mode_prompts_override_and_reset_to_default(self):
        from mode_prompts import MODE_PROMPTS

        payload = self.payload([{
            "id": "default", "label": "模型", "provider": "测试", "model": "provider-chat",
            "api_key": "test-key",
        }])
        payload["mode_prompts"] = {
            **MODE_PROMPTS,
            "research": "CUSTOM_RESEARCH_PROMPT",
        }
        prepared = self.settings.prepare(payload, self.base)
        self.assertEqual(prepared["mode_prompts"], {"research": "CUSTOM_RESEARCH_PROMPT"})
        self.settings.save(prepared, "initial")

        effective = self.settings.mode_prompts()
        self.assertEqual(effective["research"], "CUSTOM_RESEARCH_PROMPT")
        self.assertEqual(effective["agent"], MODE_PROMPTS["agent"])

        # Reset back to default removes override
        pub = self.settings.public(self.base)
        payload2 = self.payload([{
            "id": "default", "label": "模型", "provider": "测试", "model": "provider-chat",
            "api_key": "test-key",
        }])
        payload2["revision"] = pub["revision"]
        payload2["mode_prompts"] = dict(MODE_PROMPTS)
        prepared2 = self.settings.prepare(payload2, self.base)
        self.assertEqual(prepared2["mode_prompts"], {})


if __name__ == "__main__":
    unittest.main()
