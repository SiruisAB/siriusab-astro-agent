"""SSH/SFTP session profile, snippet, known_hosts, and OS-keyring secret storage."""

from __future__ import annotations

import copy
import json
import os
import re
import tempfile
import uuid
from dataclasses import dataclass
from pathlib import Path

import asyncssh

PROFILE_ID_RE = re.compile(r"[a-z0-9][a-z0-9_-]{0,47}\Z")
KEYRING_SERVICE = "astro-agent-ssh"
AUTH_TYPES = {"password", "key", "agent"}

DEFAULT_SNIPPETS = [
    {
        "id": "gpu-smi",
        "group": "集群监控",
        "name": "查看 GPU (nvidia-smi)",
        "command": "nvidia-smi",
        "auto_enter": True,
    },
    {
        "id": "slurm-queue",
        "group": "作业调度",
        "name": "Slurm 我的作业",
        "command": "squeue -u $USER",
        "auto_enter": True,
    },
    {
        "id": "disk-mem",
        "group": "系统检查",
        "name": "磁盘与内存",
        "command": "df -h && free -h",
        "auto_enter": True,
    },
    {
        "id": "tmux-ls",
        "group": "后台会话",
        "name": "列出 Tmux 会话",
        "command": "tmux ls",
        "auto_enter": True,
    },
]


def _slugify(value: str, fallback: str = "ssh") -> str:
    raw = re.sub(r"[^a-z0-9_-]+", "-", value.strip().lower()).strip("-_")
    raw = raw[:48].strip("-_")
    if raw and PROFILE_ID_RE.match(raw):
        return raw
    return f"{fallback}-{uuid.uuid4().hex[:8]}"


def _text(value, label: str, limit: int = 256, *, required: bool = False, allow_newlines: bool = False) -> str:
    if not isinstance(value, str) or len(value) > limit:
        raise ValueError(f"{label}格式不正确")
    for ch in value:
        code = ord(ch)
        if allow_newlines and ch in ("\r", "\n", "\t"):
            continue
        if code < 32:
            raise ValueError(f"{label}不能包含控制字符")
    cleaned = value.strip() if not allow_newlines else value.rstrip("\r\n")
    if required and not cleaned.strip():
        raise ValueError(f"请填写{label}")
    return cleaned


def _atomic_write_text(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=f"{path.name}.", suffix=".tmp", dir=str(path.parent))
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(content)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(tmp_path, path)
    finally:
        if tmp_path.exists():
            try:
                tmp_path.unlink()
            except OSError:
                pass


class SecretVault:
    """Stores SSH passwords and private-key passphrases in OS Credential Manager."""

    def __init__(self, service: str = KEYRING_SERVICE):
        self.service = service

    @staticmethod
    def _account(profile_id: str, kind: str) -> str:
        return f"{profile_id}:{kind}"

    def get(self, profile_id: str, kind: str) -> str | None:
        try:
            import keyring

            value = keyring.get_password(self.service, self._account(profile_id, kind))
            return value if value else None
        except Exception:
            return None

    def set(self, profile_id: str, kind: str, secret: str) -> None:
        if not secret:
            self.delete(profile_id, kind)
            return
        try:
            import keyring

            keyring.set_password(self.service, self._account(profile_id, kind), secret)
        except Exception as exc:
            raise RuntimeError(f"无法写入系统凭据管理器：{exc}") from exc

    def delete(self, profile_id: str, kind: str) -> None:
        try:
            import keyring
            from keyring.errors import PasswordDeleteError

            try:
                keyring.delete_password(self.service, self._account(profile_id, kind))
            except PasswordDeleteError:
                pass
        except Exception:
            pass

    def has(self, profile_id: str, kind: str) -> bool:
        return self.get(profile_id, kind) is not None


class MemorySecretVault(SecretVault):
    """In-memory vault for automated tests without touching OS credentials."""

    def __init__(self):
        super().__init__(service="memory-test")
        self._data: dict[tuple[str, str], str] = {}

    def get(self, profile_id: str, kind: str) -> str | None:
        val = self._data.get((profile_id, kind))
        return val if val else None

    def set(self, profile_id: str, kind: str, secret: str) -> None:
        if not secret:
            self._data.pop((profile_id, kind), None)
        else:
            self._data[(profile_id, kind)] = secret

    def delete(self, profile_id: str, kind: str) -> None:
        self._data.pop((profile_id, kind), None)


def _known_host_label(host: str, port: int) -> str:
    host = host.strip()
    if ":" in host and not (host.startswith("[") and host.endswith("]")):
        host = f"[{host}]"
    return host if port == 22 else (f"[{host}]:{port}" if not host.startswith("[") else f"{host}:{port}")


@dataclass
class HostKeyCheckResult:
    status: str  # "trusted" | "unknown" | "mismatch"
    host_label: str
    algorithm: str
    fingerprint: str
    public_key_line: str
    expected_fingerprint: str = ""


class KnownHostsStore:
    """TOFU known_hosts storage inside `.workbench/ssh_known_hosts` with optional user read-only check."""

    def __init__(self, path: Path, user_known_hosts: Path | None = None):
        self.path = Path(path)
        self.user_known_hosts = user_known_hosts

    def _read_entries(self, source: Path) -> list[tuple[str, str, str]]:
        if not source or not source.is_file():
            return []
        entries: list[tuple[str, str, str]] = []
        try:
            text = source.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            return []
        for raw_line in text.splitlines():
            line = raw_line.strip()
            if not line or line.startswith("#") or line.startswith("@"):
                continue
            parts = line.split(None, 2)
            if len(parts) < 3:
                continue
            hosts_part, algo, key_body = parts[0], parts[1], parts[2].split()[0]
            entries.append((hosts_part, algo, f"{algo} {key_body}"))
        return entries

    @staticmethod
    def _matches_host(hosts_part: str, host: str, port: int) -> bool:
        target_port = _known_host_label(host, port).lower()
        target_plain = host.strip().lower()
        for item in hosts_part.split(","):
            candidate = item.strip().lower()
            if candidate == target_port:
                return True
            if port == 22 and candidate == target_plain:
                return True
        return False

    def verify(self, host: str, port: int, server_key: asyncssh.SSHKey) -> HostKeyCheckResult:
        algo = server_key.get_algorithm()
        fingerprint = server_key.get_fingerprint("sha256")
        pub_line = server_key.export_public_key("openssh").decode("utf-8").strip()
        pub_parts = pub_line.split(None, 2)
        canonical_key = f"{pub_parts[0]} {pub_parts[1]}" if len(pub_parts) >= 2 else pub_line
        label = _known_host_label(host, port)

        workbench_entries = self._read_entries(self.path)
        user_entries = self._read_entries(self.user_known_hosts) if self.user_known_hosts else []

        matching_workbench = [
            (entry_algo, entry_key)
            for hosts_part, entry_algo, entry_key in workbench_entries
            if self._matches_host(hosts_part, host, port)
        ]
        if matching_workbench:
            for _entry_algo, entry_key in matching_workbench:
                if entry_key == canonical_key:
                    return HostKeyCheckResult("trusted", label, algo, fingerprint, canonical_key)
            first_key = matching_workbench[0][1]
            expected_fp = ""
            try:
                expected_fp = asyncssh.import_public_key(first_key).get_fingerprint("sha256")
            except Exception:
                expected_fp = first_key[:40]
            return HostKeyCheckResult(
                "mismatch",
                label,
                algo,
                fingerprint,
                canonical_key,
                expected_fingerprint=expected_fp,
            )

        # Fallback: also trust exact match from user's ~/.ssh/known_hosts
        for hosts_part, _entry_algo, entry_key in user_entries:
            if self._matches_host(hosts_part, host, port) and entry_key == canonical_key:
                return HostKeyCheckResult("trusted", label, algo, fingerprint, canonical_key)

        return HostKeyCheckResult("unknown", label, algo, fingerprint, canonical_key)

    def trust(self, host: str, port: int, public_key_line: str, *, replace: bool = False) -> str:
        key_obj = asyncssh.import_public_key(public_key_line)
        pub_line = key_obj.export_public_key("openssh").decode("utf-8").strip()
        parts = pub_line.split(None, 2)
        canonical_key = f"{parts[0]} {parts[1]}"
        label = _known_host_label(host, port)

        existing_lines: list[str] = []
        if self.path.is_file():
            try:
                existing_lines = self.path.read_text(encoding="utf-8", errors="ignore").splitlines()
            except OSError:
                existing_lines = []

        kept: list[str] = []
        for raw in existing_lines:
            stripped = raw.strip()
            if not stripped or stripped.startswith("#"):
                kept.append(raw)
                continue
            cols = stripped.split(None, 2)
            if len(cols) >= 3 and self._matches_host(cols[0], host, port):
                if replace or f"{cols[1]} {cols[2].split()[0]}" == canonical_key:
                    continue
            kept.append(raw)

        kept.append(f"{label} {canonical_key}")
        _atomic_write_text(self.path, "\n".join(kept).rstrip() + "\n")
        return key_obj.get_fingerprint("sha256")


def parse_ssh_config(text: str) -> list[dict]:
    """Parse non-wildcard Host blocks from an OpenSSH client config file."""
    blocks: list[dict] = []
    current_hosts: list[str] = []
    current_opts: dict[str, str] = {}

    def flush():
        if not current_hosts:
            return
        for alias in current_hosts:
            if any(ch in alias for ch in "*?!"):
                continue
            hostname = current_opts.get("hostname", alias).strip()
            if not hostname or any(ch.isspace() for ch in hostname):
                continue
            try:
                port = int(current_opts.get("port", "22"))
            except ValueError:
                port = 22
            if not 1 <= port <= 65535:
                port = 22
            username = current_opts.get("user", "").strip() or os.environ.get("USERNAME", "") or "root"
            key_path = current_opts.get("identityfile", "").strip().strip('"')
            auth_type = "key" if key_path else "agent"
            blocks.append(
                {
                    "id": _slugify(alias, "cfg"),
                    "name": alias,
                    "group": "SSH Config 导入",
                    "host": hostname,
                    "port": port,
                    "username": username,
                    "auth_type": auth_type,
                    "key_path": key_path,
                    "remember_secret": False,
                    "keepalive_interval": 30,
                    "startup_command": "",
                    "default_remote_dir": "",
                    "jump_profile_id": "",
                }
            )

    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        # Strip inline comments unless quoted
        if "#" in line and not line.startswith('"'):
            line = line.split("#", 1)[0].strip()
        if not line:
            continue
        if "=" in line and (line.find("=") < line.find(" ") or " " not in line):
            key, val = line.split("=", 1)
        else:
            parts = line.split(None, 1)
            if len(parts) < 2:
                continue
            key, val = parts[0], parts[1]
        key_lower = key.strip().lower()
        val = val.strip()
        if key_lower == "host":
            flush()
            current_hosts = val.split()
            current_opts = {}
        elif key_lower == "match":
            flush()
            current_hosts = []
            current_opts = {}
        elif current_hosts:
            if key_lower == "identityfile" and "identityfile" in current_opts:
                continue
            current_opts[key_lower] = val

    flush()
    return blocks


class SshStore:
    """Persistent store for SSH profiles, snippets, and known_hosts."""

    def __init__(self, root: str | Path, vault: SecretVault | None = None):
        self.root = Path(root).resolve()
        self.workbench_dir = self.root / ".workbench"
        self.path = self.workbench_dir / "ssh.json"
        user_kh = Path.home() / ".ssh" / "known_hosts"
        self.known_hosts = KnownHostsStore(self.workbench_dir / "ssh_known_hosts", user_known_hosts=user_kh)
        self.vault = vault if vault is not None else SecretVault()

    def _default_doc(self) -> dict:
        return {
            "version": 1,
            "profiles": [],
            "snippets": copy.deepcopy(DEFAULT_SNIPPETS),
        }

    def load_raw(self) -> dict:
        if not self.path.is_file():
            return self._default_doc()
        try:
            data = json.loads(self.path.read_text(encoding="utf-8"))
        except (OSError, ValueError) as exc:
            raise ValueError(f"无法读取 SSH 配置：{exc}") from exc
        if not isinstance(data, dict):
            raise ValueError("SSH 配置文件格式无效")
        profiles = data.get("profiles", [])
        snippets = data.get("snippets", DEFAULT_SNIPPETS)
        if not isinstance(profiles, list) or not isinstance(snippets, list):
            raise ValueError("SSH 配置文件格式无效")
        return {
            "version": 1,
            "profiles": profiles,
            "snippets": copy.deepcopy(snippets),
        }

    def _save_raw(self, doc: dict) -> None:
        _atomic_write_text(self.path, json.dumps(doc, ensure_ascii=False, indent=2) + "\n")

    def _public_profile(self, item: dict) -> dict:
        pid = item["id"]
        out = {
            "id": pid,
            "name": item.get("name", pid),
            "group": item.get("group", "默认分组") or "默认分组",
            "host": item["host"],
            "port": int(item.get("port", 22)),
            "username": item["username"],
            "auth_type": item.get("auth_type", "password"),
            "key_path": item.get("key_path", ""),
            "remember_secret": bool(item.get("remember_secret", True)),
            "startup_command": item.get("startup_command", ""),
            "default_remote_dir": item.get("default_remote_dir", ""),
            "keepalive_interval": int(item.get("keepalive_interval", 30)),
            "jump_profile_id": item.get("jump_profile_id", ""),
            "has_saved_password": self.vault.has(pid, "password"),
            "has_saved_passphrase": self.vault.has(pid, "passphrase"),
        }
        return out

    def list_state(self) -> dict:
        doc = self.load_raw()
        profiles = [self._public_profile(p) for p in doc["profiles"] if isinstance(p, dict) and p.get("id")]
        snippets = [s for s in doc["snippets"] if isinstance(s, dict) and s.get("id")]
        return {
            "profiles": profiles,
            "snippets": snippets,
            "keyring_backend": type(self.vault).__name__,
        }

    def get_profile(self, profile_id: str) -> dict | None:
        doc = self.load_raw()
        for p in doc["profiles"]:
            if isinstance(p, dict) and p.get("id") == profile_id:
                return self._public_profile(p)
        return None

    def get_secret(self, profile_id: str, kind: str) -> str | None:
        return self.vault.get(profile_id, kind)

    def _validate_jump_cycle(self, profiles_by_id: dict[str, dict], start_id: str, jump_id: str) -> None:
        seen = {start_id}
        curr = jump_id
        while curr:
            if curr in seen:
                raise ValueError("跳板机配置不能形成循环引用")
            seen.add(curr)
            target = profiles_by_id.get(curr)
            if not target:
                raise ValueError(f"指定的跳板机档案不存在：{curr}")
            curr = target.get("jump_profile_id", "") or ""

    def upsert_profile(self, payload: dict) -> dict:
        if not isinstance(payload, dict):
            raise ValueError("服务器配置格式无效")
        name = _text(payload.get("name", ""), "显示名称", 80, required=True)
        group = _text(payload.get("group", "默认分组") or "默认分组", "分组", 48, required=False) or "默认分组"
        host = _text(payload.get("host", ""), "主机地址", 253, required=True)
        if any(ch.isspace() for ch in host):
            raise ValueError("主机地址不能包含空白字符")
        port_raw = payload.get("port", 22)
        if isinstance(port_raw, bool) or not isinstance(port_raw, int) or not 1 <= port_raw <= 65535:
            raise ValueError("端口须为 1 到 65535 之间的整数")
        username = _text(payload.get("username", ""), "用户名", 64, required=True)
        auth_type = payload.get("auth_type", "password")
        if not isinstance(auth_type, str) or auth_type not in AUTH_TYPES:
            raise ValueError("认证方式只支持 password、key 或 agent")
        key_path = _text(payload.get("key_path", "") or "", "私钥路径", 512)
        if auth_type == "key" and not key_path:
            raise ValueError("私钥认证需要填写私钥路径")
        remember_secret = bool(payload.get("remember_secret", True))
        startup_command = _text(payload.get("startup_command", "") or "", "登录后执行命令", 500)
        default_remote_dir = _text(payload.get("default_remote_dir", "") or "", "默认远程目录", 512)
        keepalive = payload.get("keepalive_interval", 30)
        if isinstance(keepalive, bool) or not isinstance(keepalive, int) or not 0 <= keepalive <= 600:
            raise ValueError("心跳保活间隔须为 0 到 600 秒")
        jump_profile_id = _text(payload.get("jump_profile_id", "") or "", "跳板机", 48)

        raw_id = payload.get("id")
        if raw_id:
            if not isinstance(raw_id, str) or not PROFILE_ID_RE.match(raw_id):
                raise ValueError("档案 ID 格式不正确")
            pid = raw_id
        else:
            pid = _slugify(f"{name}-{host}", "ssh")

        doc = self.load_raw()
        profiles_by_id = {p["id"]: p for p in doc["profiles"] if isinstance(p, dict) and p.get("id")}
        if jump_profile_id:
            self._validate_jump_cycle(profiles_by_id, pid, jump_profile_id)

        entry = {
            "id": pid,
            "name": name,
            "group": group,
            "host": host,
            "port": port_raw,
            "username": username,
            "auth_type": auth_type,
            "key_path": key_path,
            "remember_secret": remember_secret,
            "startup_command": startup_command,
            "default_remote_dir": default_remote_dir,
            "keepalive_interval": keepalive,
            "jump_profile_id": jump_profile_id,
        }

        updated = [p for p in doc["profiles"] if p.get("id") != pid]
        # Preserve original position on edit
        idx = next((i for i, p in enumerate(doc["profiles"]) if p.get("id") == pid), None)
        if idx is None:
            updated.append(entry)
        else:
            updated = list(doc["profiles"])
            updated[idx] = entry
        doc["profiles"] = updated
        self._save_raw(doc)

        # Handle password / passphrase updates via OS Credential Manager only.
        if payload.get("clear_password"):
            self.vault.delete(pid, "password")
        elif isinstance(payload.get("password"), str) and payload["password"]:
            if remember_secret:
                self.vault.set(pid, "password", payload["password"])
            else:
                self.vault.delete(pid, "password")

        if payload.get("clear_passphrase"):
            self.vault.delete(pid, "passphrase")
        elif isinstance(payload.get("passphrase"), str) and payload["passphrase"]:
            if remember_secret:
                self.vault.set(pid, "passphrase", payload["passphrase"])
            else:
                self.vault.delete(pid, "passphrase")

        if not remember_secret:
            self.vault.delete(pid, "password")
            self.vault.delete(pid, "passphrase")

        return self._public_profile(entry)

    def delete_profile(self, profile_id: str) -> bool:
        doc = self.load_raw()
        before = len(doc["profiles"])
        doc["profiles"] = [p for p in doc["profiles"] if p.get("id") != profile_id]
        if len(doc["profiles"]) == before:
            return False
        # Clear jump references pointing to the deleted profile
        for p in doc["profiles"]:
            if p.get("jump_profile_id") == profile_id:
                p["jump_profile_id"] = ""
        self._save_raw(doc)
        self.vault.delete(profile_id, "password")
        self.vault.delete(profile_id, "passphrase")
        return True

    def import_openssh_config(self, config_path: Path | None = None) -> dict:
        target = Path(config_path) if config_path else (Path.home() / ".ssh" / "config")
        if not target.is_file():
            raise ValueError(f"未找到 OpenSSH 配置文件：{target}")
        text = target.read_text(encoding="utf-8", errors="replace")
        parsed = parse_ssh_config(text)
        doc = self.load_raw()
        existing_by_id = {p.get("id"): p for p in doc["profiles"] if isinstance(p, dict)}
        added = 0
        skipped = 0
        for item in parsed:
            if item["id"] in existing_by_id:
                skipped += 1
                continue
            doc["profiles"].append(item)
            existing_by_id[item["id"]] = item
            added += 1
        if added:
            self._save_raw(doc)
        return {"added": added, "skipped": skipped, "state": self.list_state()}

    def upsert_snippet(self, payload: dict) -> dict:
        if not isinstance(payload, dict):
            raise ValueError("命令片段格式无效")
        name = _text(payload.get("name", ""), "名称", 80, required=True)
        group = _text(payload.get("group", "常用") or "常用", "分组", 48) or "常用"
        command = _text(payload.get("command", ""), "命令内容", 4000, required=True, allow_newlines=True)
        auto_enter = bool(payload.get("auto_enter", True))
        raw_id = payload.get("id")
        if raw_id:
            if not isinstance(raw_id, str) or not PROFILE_ID_RE.match(raw_id):
                raise ValueError("片段 ID 格式不正确")
            sid = raw_id
        else:
            sid = _slugify(name, "cmd")

        doc = self.load_raw()
        entry = {
            "id": sid,
            "group": group,
            "name": name,
            "command": command,
            "auto_enter": auto_enter,
        }
        idx = next((i for i, s in enumerate(doc["snippets"]) if s.get("id") == sid), None)
        if idx is None:
            doc["snippets"].append(entry)
        else:
            doc["snippets"][idx] = entry
        self._save_raw(doc)
        return entry

    def delete_snippet(self, snippet_id: str) -> bool:
        doc = self.load_raw()
        before = len(doc["snippets"])
        doc["snippets"] = [s for s in doc["snippets"] if s.get("id") != snippet_id]
        if len(doc["snippets"]) == before:
            return False
        self._save_raw(doc)
        return True
