"""Tests for WindTerm-style SSH/SFTP profile store, known_hosts verification, and live SSH/SFTP endpoints."""

from __future__ import annotations

import asyncio
import base64
import json
import tempfile
import unittest
from pathlib import Path

import asyncssh
from aiohttp.test_utils import TestClient, TestServer

from ssh_store import MemorySecretVault, SshStore, parse_ssh_config
import workspace


class _LocalTestSftpServer(asyncssh.SFTPServer):
    def __init__(self, chan, root_dir: Path):
        super().__init__(chan, chroot=str(root_dir))


class _LocalTestSshServer(asyncssh.SSHServer):
    def __init__(self, sftp_root: Path):
        self.sftp_root = sftp_root

    def connection_made(self, conn):
        self._conn = conn

    def password_auth_supported(self):
        return True

    def validate_password(self, username, password):
        return username == "tester" and password == "s3cret!"

    def session_requested(self):
        return asyncssh.SSHServerProcess(
            self._handle_process,
            sftp_factory=lambda chan: _LocalTestSftpServer(chan, self.sftp_root),
            allow_scp=False,
        )

    async def _handle_process(self, process: asyncssh.SSHServerProcess):
        process.stdout.write("WELCOME_LOCAL_SSH\r\n")
        async for chunk in process.stdin:
            text = chunk if isinstance(chunk, str) else chunk.decode("utf-8", errors="replace")
            if "exit" in text:
                process.stdout.write("BYE\r\n")
                process.exit(0)
                return
            process.stdout.write(f"ECHO:{text}")


class SshStoreTests(unittest.TestCase):
    def test_profile_keeps_secrets_in_vault_and_rejects_jump_cycles(self):
        with tempfile.TemporaryDirectory() as tmp:
            vault = MemorySecretVault()
            store = SshStore(tmp, vault=vault)
            saved = store.upsert_profile(
                {
                    "name": "GPU Node",
                    "group": "Compute",
                    "host": "gpu.example.internal",
                    "port": 2222,
                    "username": "astro",
                    "auth_type": "password",
                    "password": "top-secret-password",
                    "remember_secret": True,
                }
            )
            self.assertTrue(saved["has_saved_password"])
            self.assertNotIn("password", saved)

            raw = (Path(tmp) / ".workbench" / "ssh.json").read_text(encoding="utf-8")
            self.assertNotIn("top-secret-password", raw)
            self.assertEqual(vault.get(saved["id"], "password"), "top-secret-password")

            bastion = store.upsert_profile(
                {
                    "id": "bastion",
                    "name": "Bastion",
                    "host": "bastion.example.internal",
                    "port": 22,
                    "username": "jump",
                    "auth_type": "agent",
                }
            )
            with self.assertRaises(ValueError):
                store.upsert_profile(
                    {
                        "id": "bastion",
                        "name": "Bastion",
                        "host": "bastion.example.internal",
                        "port": 22,
                        "username": "jump",
                        "auth_type": "agent",
                        "jump_profile_id": "bastion",
                    }
                )
            self.assertEqual(bastion["id"], "bastion")

    def test_known_hosts_tofu_and_mismatch_detection(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = SshStore(tmp, vault=MemorySecretVault())
            key1 = asyncssh.generate_private_key("ssh-ed25519").convert_to_public()
            key2 = asyncssh.generate_private_key("ssh-ed25519").convert_to_public()

            chk1 = store.known_hosts.verify("node1.local", 22, key1)
            self.assertEqual(chk1.status, "unknown")

            store.known_hosts.trust("node1.local", 22, chk1.public_key_line)
            chk_ok = store.known_hosts.verify("node1.local", 22, key1)
            self.assertEqual(chk_ok.status, "trusted")

            chk_bad = store.known_hosts.verify("node1.local", 22, key2)
            self.assertEqual(chk_bad.status, "mismatch")
            self.assertNotEqual(chk_bad.fingerprint, chk_bad.expected_fingerprint)

    def test_parse_openssh_config_skips_wildcards(self):
        cfg = """
        Host *
            ServerAliveInterval 60

        Host cluster-a
            HostName 10.10.1.5
            Port 2202
            User researcher
            IdentityFile ~/.ssh/id_ed25519
        """
        items = parse_ssh_config(cfg)
        self.assertEqual(len(items), 1)
        self.assertEqual(items[0]["name"], "cluster-a")
        self.assertEqual(items[0]["host"], "10.10.1.5")
        self.assertEqual(items[0]["port"], 2202)
        self.assertEqual(items[0]["username"], "researcher")
        self.assertEqual(items[0]["auth_type"], "key")


class LiveSshAndSftpEndpointTests(unittest.IsolatedAsyncioTestCase):
    async def test_live_ssh_tofu_websocket_and_sftp_roundtrip(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "workbench"
            root.mkdir()
            remote_root = Path(tmp) / "remote"
            remote_root.mkdir()
            (remote_root / "notes.txt").write_text("initial remote line\n", encoding="utf-8", newline="\n")
            local_upload = Path(tmp) / "upload.txt"
            local_upload.write_text("uploaded payload", encoding="utf-8", newline="\n")
            local_download = Path(tmp) / "downloaded.txt"

            host_key = asyncssh.generate_private_key("ssh-ed25519")
            ssh_server = await asyncssh.create_server(
                lambda: _LocalTestSshServer(remote_root),
                "127.0.0.1",
                0,
                server_host_keys=[host_key],
                sftp_factory=lambda chan: _LocalTestSftpServer(chan, remote_root),
                process_factory=_LocalTestSshServer(remote_root)._handle_process,
            )
            ssh_port = ssh_server.sockets[0].getsockname()[1]

            app = workspace.create_app(root, profiles={}, warmup=False)
            server = TestServer(app)
            client = TestClient(server)
            await client.start_server()
            origin = {"Origin": f"http://127.0.0.1:{server.port}"}
            try:
                open_resp = await client.post(
                    "/api/ssh/tabs/open",
                    headers=origin,
                    json={
                        "host": "127.0.0.1",
                        "port": ssh_port,
                        "username": "tester",
                        "auth_type": "password",
                        "password": "s3cret!",
                        "cols": 80,
                        "rows": 24,
                    },
                )
                self.assertEqual(open_resp.status, 200)
                tab = (await open_resp.json())["tab"]
                tab_id = tab["tab_id"]

                # First connection must stop at TOFU host key confirmation
                ws = await client.ws_connect(f"/api/ssh/ws/{tab_id}", headers=origin)
                state = None
                for _ in range(20):
                    msg = await ws.receive_json(timeout=5)
                    cur = msg.get("tab") or {}
                    if cur.get("status") == "host_key_confirm":
                        state = cur
                        break
                self.assertIsNotNone(state)
                self.assertEqual(state["pending_host_key"]["status"], "unknown")

                trust_resp = await client.post(f"/api/ssh/tabs/{tab_id}/trust-host", headers=origin, json={})
                self.assertEqual(trust_resp.status, 200)

                connected = False
                received_text = ""
                for _ in range(30):
                    msg = await ws.receive_json(timeout=5)
                    if msg.get("kind") == "state" and msg["tab"]["status"] == "connected":
                        connected = True
                    elif msg.get("kind") == "output":
                        received_text += base64.b64decode(msg["data_b64"]).decode("utf-8", errors="replace")
                        if "WELCOME_LOCAL_SSH" in received_text and connected:
                            break
                self.assertTrue(connected)
                self.assertIn("WELCOME_LOCAL_SSH", received_text)

                # Send terminal input and verify echo
                await ws.send_json({"kind": "input", "data": "hello-windterm\n"})
                for _ in range(20):
                    msg = await ws.receive_json(timeout=5)
                    if msg.get("kind") == "output":
                        received_text += base64.b64decode(msg["data_b64"]).decode("utf-8", errors="replace")
                        if "ECHO:hello-windterm" in received_text:
                            break
                self.assertIn("ECHO:hello-windterm", received_text)

                # SFTP list, preview, write, mkdir, upload-local, download-local, delete
                list_resp = await client.get(f"/api/ssh/tabs/{tab_id}/sftp/list")
                self.assertEqual(list_resp.status, 200)
                listing = await list_resp.json()
                self.assertTrue(any(e["name"] == "notes.txt" for e in listing["entries"]))

                prev_resp = await client.get(f"/api/ssh/tabs/{tab_id}/sftp/preview", params={"path": "/notes.txt"})
                self.assertEqual(prev_resp.status, 200)
                self.assertEqual((await prev_resp.json())["text"], "initial remote line\n")

                write_resp = await client.post(
                    f"/api/ssh/tabs/{tab_id}/sftp/write",
                    headers=origin,
                    json={"path": "/notes.txt", "content": "updated over sftp\n"},
                )
                self.assertEqual(write_resp.status, 200)
                self.assertEqual((remote_root / "notes.txt").read_text(encoding="utf-8"), "updated over sftp\n")

                up_resp = await client.post(
                    f"/api/ssh/tabs/{tab_id}/sftp/upload-local",
                    headers=origin,
                    json={"local_path": str(local_upload), "remote_dir": "/"},
                )
                self.assertEqual(up_resp.status, 200)
                self.assertEqual((remote_root / "upload.txt").read_text(encoding="utf-8"), "uploaded payload")

                dl_resp = await client.post(
                    f"/api/ssh/tabs/{tab_id}/sftp/download-local",
                    headers=origin,
                    json={"remote_path": "/upload.txt", "local_path": str(local_download)},
                )
                self.assertEqual(dl_resp.status, 200)
                self.assertEqual(local_download.read_text(encoding="utf-8"), "uploaded payload")

                await ws.close()
                close_resp = await client.post(f"/api/ssh/tabs/{tab_id}/close", headers=origin, json={})
                self.assertEqual(close_resp.status, 200)
            finally:
                await client.close()
                ssh_server.close()
                await ssh_server.wait_closed()


if __name__ == "__main__":
    unittest.main()
