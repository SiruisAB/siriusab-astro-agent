import unittest
from types import SimpleNamespace

import httpx

from turn_control import TurnControl, TurnStopped


class TurnControlTests(unittest.TestCase):
    def test_stopped_turn_does_not_cancel_other_turns_sharing_a_transport(self):
        observed = []

        class OpenStream(httpx.SyncByteStream):
            def __iter__(self):
                yield b"ok"

        def reply(_request):
            return httpx.Response(200, stream=OpenStream())

        def original_hook(request):
            observed.append(request.url.path)

        with httpx.Client(base_url="http://test.local", transport=httpx.MockTransport(reply),
                          event_hooks={"request": [original_hook]}) as client:
            model = SimpleNamespace(root_client=SimpleNamespace(_client=client))
            first, second = TurnControl(), TurnControl()
            with first.activate():
                first.track_model(model)
                first.track_model(model)
                self.assertEqual(len(client.event_hooks["request"]), 2)
                with client.stream("GET", "/first") as first_response:
                    with second.activate():
                        second.track_model(model)
                        with client.stream("GET", "/second") as second_response:
                            first.stop()
                            self.assertTrue(first_response.is_closed)
                            self.assertFalse(second_response.is_closed)
                            self.assertEqual(client.get("/second-again").text, "ok")
                    with self.assertRaises(TurnStopped):
                        client.get("/stopped-first")
            self.assertEqual(client.event_hooks["request"], [original_hook])
            self.assertEqual(client.event_hooks["response"], [])
            self.assertEqual(client.get("/after-both").text, "ok")
        self.assertEqual(observed, ["/first", "/second", "/second-again", "/stopped-first", "/after-both"])


if __name__ == "__main__":
    unittest.main()
