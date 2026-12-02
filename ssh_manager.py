"""Async SSH terminal session and SFTP manager powered by asyncssh."""

from __future__ import annotations

import asyncio
import base64
import posixpath
import stat
import uuid
from collections import deque
from contextlib import suppress
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

import asyncssh

from ssh_store import HostKeyCheckResult, SshStore

OUTPUT_BUFFER_MAX_BYTES = 256 * 1024
SFTP_PREVIEW_MAX_BYTES = 256 * 1024


def _format_mode(mode: int | None) -> str:
    if mode is None:
        return "---------"
    try:
        return stat.filemode(mode)
    except Exception:
        return "---------"


def _format_mtime(mtime: float | int | None) -> str:
    if mtime is None:
        return ""
    try:
        return datetime.fromtimestamp(float(mtime), tz=timezone.utc).astimezone().strftime("%Y-%m-%d %H:%M")
    except Exception:
        return ""


def _parse_quick_target(target: str) -> tuple[str, str, int]:
    raw = target.strip()
    if not raw or any(ch.isspace() for ch in raw):
        raise ValueError("请输入合法的 SSH 目标，例如 user@server 或 user@server:2222")
    username = ""
    if "@" in raw:
        username, raw = raw.split("@", 1)
        username = username.strip()
    port = 22
    host = raw
    if raw.startswith("[") and "]" in raw:
        host_part, rest = raw[1:].split("]", 1)
        host = host_part.strip()
        if rest.startswith(":"):
            try:
                port = int(rest[1:])
            except ValueError as exc:
                raise ValueError("端口必须为数字") from exc
    elif raw.count(":") == 1:
        host_part, port_part = raw.split(":", 1)
        host = host_part.strip()
        try:
            port = int(port_part)
        except ValueError as exc:
            raise ValueError("端口必须为数字") from exc
    if not host:
        raise ValueError("主机地址不能为空")
    if not 1 <= port <= 65535:
        raise ValueError("端口须为 1 到 65535 之间")
    return username or "root", host, port


class _HostKeyCheckingClient(asyncssh.SSHClient):
    def __init__(self, store: SshStore, host: str, port: int):
        self.store = store
        self.host = host
        self.port = port
        self.check_result: HostKeyCheckResult | None = None

    def validate_host_public_key(self, host: str, addr: str, port: int, key: asyncssh.SSHKey) -> bool:
        self.check_result = self.store.known_hosts.verify(self.host, self.port, key)
        return self.check_result.status == "trusted"


@dataclass
class SshSessionTab:
    tab_id: str
    title: str
    host: str
    port: int
    username: str
    auth_type: str
    profile_id: str = ""
    key_path: str = ""
    keepalive_interval: int = 30
    startup_command: str = ""
    default_remote_dir: str = ""
    jump_profile_id: str = ""
    cols: int = 100
    rows: int = 30
    status: str = "connecting"
    error: str = ""
    pending_host_key: dict[str, Any] | None = None
    auth_prompt: dict[str, Any] | None = None
    remote_cwd: str = ""
    conn: asyncssh.SSHClientConnection | None = None
    jump_conns: list[asyncssh.SSHClientConnection] = field(default_factory=list)
    process: asyncssh.SSHClientProcess | None = None
    sftp: asyncssh.SFTPClient | None = None
    reader_tasks: list[asyncio.Task] = field(default_factory=list)
    connect_task: asyncio.Task | None = None
    subscribers: set[asyncio.Queue] = field(default_factory=set)
    output_chunks: deque[bytes] = field(default_factory=deque)
    output_bytes: int = 0
    seq: int = 0
    runtime_password: str | None = None
    runtime_passphrase: str | None = None
    sftp_lock: asyncio.Lock = field(default_factory=asyncio.Lock)

    def append_output(self, chunk: bytes) -> None:
        if not chunk:
            return
        self.output_chunks.append(chunk)
        self.output_bytes += len(chunk)
        while self.output_bytes > OUTPUT_BUFFER_MAX_BYTES and self.output_chunks:
            removed = self.output_chunks.popleft()
            self.output_bytes -= len(removed)
        self.seq += 1
        b64 = base64.b64encode(chunk).decode("ascii")
        self.broadcast({"kind": "output", "data_b64": b64, "seq": self.seq})

    def broadcast(self, event: dict[str, Any]) -> None:
        for q in list(self.subscribers):
            try:
                if q.full():
                    with suppress(asyncio.QueueEmpty):
                        q.get_nowait()
                q.put_nowait(event)
            except Exception:
                pass

    def snapshot_bytes(self) -> bytes:
        return b"".join(self.output_chunks)

    def to_public(self) -> dict[str, Any]:
        return {
            "tab_id": self.tab_id,
            "profile_id": self.profile_id,
            "title": self.title,
            "host": self.host,
            "port": self.port,
            "username": self.username,
            "auth_type": self.auth_type,
            "cols": self.cols,
            "rows": self.rows,
            "status": self.status,
            "error": self.error,
            "pending_host_key": self.pending_host_key,
            "auth_prompt": self.auth_prompt,
            "remote_cwd": self.remote_cwd or self.default_remote_dir or "",
            "seq": self.seq,
        }


class SshManager:
    """Owns all live SSH terminal sessions and SFTP clients for the workbench."""

    def __init__(self, store: SshStore):
        self.store = store
        self.tabs: dict[str, SshSessionTab] = {}
        self.tab_order: list[str] = []

    def list_tabs(self) -> list[dict[str, Any]]:
        return [self.tabs[tid].to_public() for tid in self.tab_order if tid in self.tabs]

    def get_tab(self, tab_id: str) -> SshSessionTab:
        tab = self.tabs.get(tab_id)
        if not tab:
            raise KeyError("终端标签不存在或已关闭")
        return tab

    async def open_tab(self, payload: dict[str, Any]) -> dict[str, Any]:
        cols = int(payload.get("cols") or 100)
        rows = int(payload.get("rows") or 30)
        cols = max(20, min(400, cols))
        rows = max(8, min(160, rows))

        profile_id = (payload.get("profile_id") or "").strip()
        if profile_id:
            profile = self.store.get_profile(profile_id)
            if not profile:
                raise ValueError("所选 SSH 服务器档案不存在")
            title = profile["name"]
            host = profile["host"]
            port = int(profile["port"])
            username = profile["username"]
            auth_type = profile["auth_type"]
            key_path = profile.get("key_path", "")
            keepalive = int(profile.get("keepalive_interval", 30))
            startup_command = profile.get("startup_command", "")
            default_remote_dir = profile.get("default_remote_dir", "")
            jump_profile_id = profile.get("jump_profile_id", "")
        else:
            quick = (payload.get("target") or "").strip()
            if quick:
                username, host, port = _parse_quick_target(quick)
            else:
                host = (payload.get("host") or "").strip()
                username = (payload.get("username") or "").strip() or "root"
                port = int(payload.get("port") or 22)
                if not host or not 1 <= port <= 65535:
                    raise ValueError("请输入合法的 SSH 主机和端口")
            auth_type = payload.get("auth_type") or ("key" if payload.get("key_path") else "password")
            key_path = (payload.get("key_path") or "").strip()
            keepalive = 30
            startup_command = ""
            default_remote_dir = ""
            jump_profile_id = ""
            title = f"{username}@{host}" if port == 22 else f"{username}@{host}:{port}"

        tab_id = uuid.uuid4().hex[:12]
        tab = SshSessionTab(
            tab_id=tab_id,
            title=title,
            host=host,
            port=port,
            username=username,
            auth_type=auth_type,
            profile_id=profile_id,
            key_path=key_path,
            keepalive_interval=keepalive,
            startup_command=startup_command,
            default_remote_dir=default_remote_dir,
            jump_profile_id=jump_profile_id,
            cols=cols,
            rows=rows,
            runtime_password=payload.get("password") or None,
            runtime_passphrase=payload.get("passphrase") or None,
        )
        self.tabs[tab_id] = tab
        self.tab_order.append(tab_id)
        self._start_connect(tab)
        return tab.to_public()

    def _start_connect(self, tab: SshSessionTab) -> None:
        if tab.connect_task and not tab.connect_task.done():
            tab.connect_task.cancel()
        tab.status = "connecting"
        tab.error = ""
        tab.pending_host_key = None
        tab.auth_prompt = None
        tab.broadcast({"kind": "state", "tab": tab.to_public()})
        tab.connect_task = asyncio.create_task(self._connect_flow(tab))

    async def reconnect_tab(
        self,
        tab_id: str,
        *,
        password: str | None = None,
        passphrase: str | None = None,
        remember: bool = False,
        cols: int | None = None,
        rows: int | None = None,
    ) -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        if cols:
            tab.cols = max(20, min(400, int(cols)))
        if rows:
            tab.rows = max(8, min(160, int(rows)))
        if password is not None and password != "":
            tab.runtime_password = password
            if remember and tab.profile_id:
                self.store.vault.set(tab.profile_id, "password", password)
        if passphrase is not None and passphrase != "":
            tab.runtime_passphrase = passphrase
            if remember and tab.profile_id:
                self.store.vault.set(tab.profile_id, "passphrase", passphrase)
        await self._teardown_connection(tab)
        self._start_connect(tab)
        return tab.to_public()

    async def trust_host_and_reconnect(self, tab_id: str) -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        pending = tab.pending_host_key
        if not pending:
            raise ValueError("当前没有待确认的主机指纹")
        self.store.known_hosts.trust(
            pending["host"],
            int(pending["port"]),
            pending["public_key_line"],
            replace=(pending.get("status") == "mismatch"),
        )
        tab.pending_host_key = None
        await self._teardown_connection(tab)
        self._start_connect(tab)
        return tab.to_public()

    def _resolve_password(self, tab: SshSessionTab, profile_id: str) -> str | None:
        if tab.runtime_password:
            return tab.runtime_password
        if profile_id:
            return self.store.get_secret(profile_id, "password")
        return None

    def _resolve_passphrase(self, tab: SshSessionTab, profile_id: str) -> str | None:
        if tab.runtime_passphrase:
            return tab.runtime_passphrase
        if profile_id:
            return self.store.get_secret(profile_id, "passphrase")
        return None

    async def _connect_single(
        self,
        *,
        host: str,
        port: int,
        username: str,
        auth_type: str,
        key_path: str,
        keepalive: int,
        password: str | None,
        passphrase: str | None,
        tunnel=None,
    ) -> asyncssh.SSHClientConnection:
        def client_factory():
            return _HostKeyCheckingClient(self.store, host, port)

        kwargs: dict[str, Any] = {
            "host": host,
            "port": port,
            "username": username,
            "client_factory": client_factory,
            "keepalive_interval": keepalive if keepalive > 0 else None,
            "connect_timeout": 15,
            "encoding": None,
        }
        if tunnel is not None:
            kwargs["tunnel"] = tunnel

        if auth_type == "password":
            if not password:
                raise _MissingSecretError("password", "请输入 SSH 登录密码")
            kwargs["password"] = password
            kwargs["client_keys"] = []
            kwargs["agent_path"] = None
        elif auth_type == "key":
            expanded = str(Path(key_path).expanduser())
            if not Path(expanded).is_file():
                raise ValueError(f"找不到私钥文件：{expanded}")
            try:
                pkey = asyncssh.read_private_key(expanded, passphrase=passphrase)
            except asyncssh.KeyImportError as exc:
                msg = str(exc).lower()
                if "passphrase" in msg or "encrypted" in msg or "decrypt" in msg:
                    raise _MissingSecretError("passphrase", "私钥受口令保护，请输入私钥口令") from exc
                raise ValueError(f"无法读取私钥：{exc}") from exc
            kwargs["client_keys"] = [pkey]
            kwargs["password"] = None
            kwargs["agent_path"] = None
        else:
            # agent auth uses local SSH agent / OpenSSH default keys if available
            pass

        conn = await asyncssh.connect(**kwargs)
        return conn

    async def _connect_jump_chain(self, tab: SshSessionTab) -> tuple[Any, list[asyncssh.SSHClientConnection]]:
        chain_ids: list[str] = []
        curr = tab.jump_profile_id
        seen = {tab.profile_id} if tab.profile_id else set()
        while curr:
            if curr in seen:
                raise ValueError("跳板机配置存在循环")
            seen.add(curr)
            chain_ids.append(curr)
            prof = self.store.get_profile(curr)
            if not prof:
                raise ValueError(f"跳板机档案不存在：{curr}")
            curr = prof.get("jump_profile_id", "") or ""
        chain_ids.reverse()
        conns: list[asyncssh.SSHClientConnection] = []
        tunnel = None
        try:
            for pid in chain_ids:
                prof = self.store.get_profile(pid)
                assert prof is not None
                pwd = self.store.get_secret(pid, "password")
                pph = self.store.get_secret(pid, "passphrase")
                conn = await self._connect_single(
                    host=prof["host"],
                    port=int(prof["port"]),
                    username=prof["username"],
                    auth_type=prof["auth_type"],
                    key_path=prof.get("key_path", ""),
                    keepalive=int(prof.get("keepalive_interval", 30)),
                    password=pwd,
                    passphrase=pph,
                    tunnel=tunnel,
                )
                conns.append(conn)
                tunnel = conn
            return tunnel, conns
        except Exception:
            for c in reversed(conns):
                with suppress(Exception):
                    c.close()
            raise

    async def _connect_flow(self, tab: SshSessionTab) -> None:
        try:
            tunnel = None
            jump_conns: list[asyncssh.SSHClientConnection] = []
            if tab.jump_profile_id:
                tunnel, jump_conns = await self._connect_jump_chain(tab)
            tab.jump_conns = jump_conns

            password = self._resolve_password(tab, tab.profile_id)
            passphrase = self._resolve_passphrase(tab, tab.profile_id)

            client_holder: list[_HostKeyCheckingClient] = []

            def factory():
                c = _HostKeyCheckingClient(self.store, tab.host, tab.port)
                client_holder.append(c)
                return c

            kwargs: dict[str, Any] = {
                "host": tab.host,
                "port": tab.port,
                "username": tab.username,
                "client_factory": factory,
                "keepalive_interval": tab.keepalive_interval if tab.keepalive_interval > 0 else None,
                "connect_timeout": 15,
                "encoding": None,
            }
            if tunnel is not None:
                kwargs["tunnel"] = tunnel

            if tab.auth_type == "password":
                if not password:
                    raise _MissingSecretError("password", "请输入 SSH 登录密码")
                kwargs["password"] = password
                kwargs["client_keys"] = []
                kwargs["agent_path"] = None
            elif tab.auth_type == "key":
                expanded = str(Path(tab.key_path).expanduser())
                if not Path(expanded).is_file():
                    raise ValueError(f"找不到私钥文件：{expanded}")
                try:
                    pkey = asyncssh.read_private_key(expanded, passphrase=passphrase)
                except asyncssh.KeyImportError as exc:
                    msg = str(exc).lower()
                    if "passphrase" in msg or "encrypted" in msg or "decrypt" in msg:
                        raise _MissingSecretError("passphrase", "私钥受口令保护，请输入私钥口令") from exc
                    raise ValueError(f"无法读取私钥：{exc}") from exc
                kwargs["client_keys"] = [pkey]
                kwargs["password"] = None
                kwargs["agent_path"] = None

            try:
                conn = await asyncssh.connect(**kwargs)
            except asyncssh.HostKeyNotVerifiable as exc:
                chk = client_holder[-1].check_result if client_holder else None
                if chk and chk.status in {"unknown", "mismatch"}:
                    tab.status = "host_key_confirm"
                    tab.pending_host_key = {
                        "status": chk.status,
                        "host": tab.host,
                        "port": tab.port,
                        "host_label": chk.host_label,
                        "algorithm": chk.algorithm,
                        "fingerprint": chk.fingerprint,
                        "expected_fingerprint": chk.expected_fingerprint,
                        "public_key_line": chk.public_key_line,
                    }
                    tab.error = (
                        "远程主机密钥已变更，请谨慎核对指纹"
                        if chk.status == "mismatch"
                        else "首次连接此主机，请核对并确认主机指纹"
                    )
                    tab.broadcast({"kind": "state", "tab": tab.to_public()})
                    return
                raise ValueError(f"主机密钥校验失败：{exc}") from exc

            tab.conn = conn
            process = await conn.create_process(
                term_type="xterm-256color",
                term_size=(tab.cols, tab.rows),
                encoding=None,
                env={"LANG": "en_US.UTF-8"},
            )
            tab.process = process
            tab.status = "connected"
            tab.error = ""
            tab.broadcast({"kind": "state", "tab": tab.to_public()})

            tab.reader_tasks = [
                asyncio.create_task(self._pump_stream(tab, process.stdout)),
                asyncio.create_task(self._pump_stream(tab, process.stderr)),
                asyncio.create_task(self._wait_exit(tab, process)),
            ]

            if tab.startup_command.strip():
                cmd_text = tab.startup_command.rstrip("\r\n") + "\n"
                process.stdin.write(cmd_text.encode("utf-8"))
        except asyncio.CancelledError:
            pass
        except _MissingSecretError as exc:
            tab.status = "auth_required"
            tab.auth_prompt = {"kind": exc.kind, "message": exc.message}
            tab.error = exc.message
            tab.broadcast({"kind": "state", "tab": tab.to_public()})
        except asyncssh.PermissionDenied:
            kind = "passphrase" if tab.auth_type == "key" else "password"
            msg = "认证被拒绝，请检查用户名、密码或私钥权限"
            tab.status = "auth_required" if tab.auth_type == "password" else "error"
            if tab.auth_type == "password":
                tab.runtime_password = None
                tab.auth_prompt = {"kind": kind, "message": "密码认证失败，请重新输入密码"}
            tab.error = msg
            tab.broadcast({"kind": "state", "tab": tab.to_public()})
        except Exception as exc:
            tab.status = "error"
            tab.error = str(exc) or type(exc).__name__
            tab.broadcast({"kind": "state", "tab": tab.to_public()})

    async def _pump_stream(self, tab: SshSessionTab, stream) -> None:
        try:
            while True:
                data = await stream.read(8192)
                if not data:
                    break
                if isinstance(data, str):
                    data = data.encode("utf-8", errors="replace")
                tab.append_output(data)
        except asyncio.CancelledError:
            pass
        except Exception:
            pass

    async def _wait_exit(self, tab: SshSessionTab, process: asyncssh.SSHClientProcess) -> None:
        try:
            status = await process.wait()
            code = getattr(status, "exit_status", None)
            if tab.status == "connected":
                tab.status = "disconnected"
                if code not in (None, 0):
                    tab.error = f"远程 Shell 已退出（退出码 {code}）"
                tab.broadcast({"kind": "state", "tab": tab.to_public()})
        except asyncio.CancelledError:
            pass
        except Exception as exc:
            if tab.status == "connected":
                tab.status = "disconnected"
                tab.error = str(exc)
                tab.broadcast({"kind": "state", "tab": tab.to_public()})

    async def _teardown_connection(self, tab: SshSessionTab) -> None:
        for task in tab.reader_tasks:
            task.cancel()
        for task in tab.reader_tasks:
            with suppress(asyncio.CancelledError, Exception):
                await task
        tab.reader_tasks.clear()
        if tab.sftp is not None:
            with suppress(Exception):
                tab.sftp.exit()
            tab.sftp = None
        if tab.process is not None:
            with suppress(Exception):
                tab.process.close()
            tab.process = None
        if tab.conn is not None:
            with suppress(Exception):
                tab.conn.close()
            tab.conn = None
        for jc in reversed(tab.jump_conns):
            with suppress(Exception):
                jc.close()
        tab.jump_conns.clear()

    async def close_tab(self, tab_id: str) -> None:
        tab = self.tabs.pop(tab_id, None)
        if not tab:
            return
        if tab_id in self.tab_order:
            self.tab_order.remove(tab_id)
        if tab.connect_task and not tab.connect_task.done():
            tab.connect_task.cancel()
            with suppress(asyncio.CancelledError, Exception):
                await tab.connect_task
        await self._teardown_connection(tab)
        tab.status = "disconnected"
        tab.broadcast({"kind": "closed"})

    async def close_all(self) -> None:
        for tid in list(self.tab_order):
            await self.close_tab(tid)

    async def send_input(self, tab_id: str, data: str) -> None:
        tab = self.get_tab(tab_id)
        if tab.process is None or tab.status != "connected":
            raise ValueError("终端尚未连接")
        tab.process.stdin.write(data.encode("utf-8"))

    async def resize(self, tab_id: str, cols: int, rows: int) -> None:
        tab = self.get_tab(tab_id)
        cols = max(20, min(400, int(cols)))
        rows = max(8, min(160, int(rows)))
        if tab.cols == cols and tab.rows == rows:
            return
        tab.cols = cols
        tab.rows = rows
        if tab.process is not None and tab.status == "connected":
            with suppress(Exception):
                tab.process.change_terminal_size(cols, rows)

    async def _ensure_sftp(self, tab: SshSessionTab) -> asyncssh.SFTPClient:
        if tab.conn is None or tab.status != "connected":
            raise ValueError("请先建立 SSH 连接后再使用 SFTP")
        async with tab.sftp_lock:
            if tab.sftp is None:
                tab.sftp = await tab.conn.start_sftp_client()
            return tab.sftp

    async def sftp_list(self, tab_id: str, path: str = "") -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        sftp = await self._ensure_sftp(tab)
        target = path.strip() or tab.remote_cwd or tab.default_remote_dir or "."
        resolved = await sftp.realpath(target)
        tab.remote_cwd = resolved
        entries = []
        async for entry in sftp.scandir(resolved):
            name = entry.filename
            if name in {".", ".."}:
                continue
            attrs = entry.attrs
            mode = attrs.permissions if attrs else None
            is_dir = stat.S_ISDIR(mode) if mode is not None else False
            is_link = stat.S_ISLNK(mode) if mode is not None else False
            full_path = posixpath.join(resolved, name)
            if is_link and not is_dir:
                with suppress(Exception):
                    target_attrs = await sftp.stat(full_path)
                    if target_attrs and target_attrs.permissions is not None:
                        is_dir = stat.S_ISDIR(target_attrs.permissions)
            entries.append(
                {
                    "name": name,
                    "path": full_path,
                    "is_dir": is_dir,
                    "is_link": is_link,
                    "size": int(attrs.size or 0) if attrs else 0,
                    "mode": _format_mode(mode),
                    "mtime": _format_mtime(attrs.mtime if attrs else None),
                }
            )
        entries.sort(key=lambda item: (not item["is_dir"], item["name"].casefold()))
        parent = posixpath.dirname(resolved.rstrip("/")) or "/"
        if resolved == "/":
            parent = "/"
        return {"cwd": resolved, "parent": parent, "entries": entries}

    async def sftp_preview(self, tab_id: str, path: str) -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        sftp = await self._ensure_sftp(tab)
        remote = path.strip()
        if not remote:
            raise ValueError("请提供远程文件路径")
        info = await sftp.stat(remote)
        size = int(info.size or 0)
        truncated = size > SFTP_PREVIEW_MAX_BYTES
        async with sftp.open(remote, "rb") as handle:
            raw = await handle.read(SFTP_PREVIEW_MAX_BYTES)
        if b"\x00" in raw[:4096]:
            return {
                "path": remote,
                "size": size,
                "is_binary": True,
                "truncated": truncated,
                "text": "",
            }
        return {
            "path": remote,
            "size": size,
            "is_binary": False,
            "truncated": truncated,
            "text": raw.decode("utf-8", errors="replace"),
        }

    async def sftp_write(self, tab_id: str, path: str, content: str) -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        sftp = await self._ensure_sftp(tab)
        remote = path.strip()
        if not remote:
            raise ValueError("请提供远程文件路径")
        data = content.encode("utf-8")
        async with sftp.open(remote, "wb") as handle:
            await handle.write(data)
        return {"ok": True, "path": remote, "size": len(data)}

    async def sftp_mkdir(self, tab_id: str, path: str) -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        sftp = await self._ensure_sftp(tab)
        remote = path.strip()
        if not remote:
            raise ValueError("请输入文件夹路径")
        await sftp.mkdir(remote)
        return {"ok": True, "path": remote}

    async def sftp_rename(self, tab_id: str, old_path: str, new_path: str) -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        sftp = await self._ensure_sftp(tab)
        src, dst = old_path.strip(), new_path.strip()
        if not src or not dst:
            raise ValueError("请提供原路径和目标路径")
        await sftp.rename(src, dst)
        return {"ok": True, "path": dst}

    async def sftp_delete(self, tab_id: str, path: str, *, is_dir: bool = False) -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        sftp = await self._ensure_sftp(tab)
        remote = path.strip()
        if not remote or remote == "/":
            raise ValueError("拒绝删除根路径或空路径")
        if is_dir:
            await sftp.rmtree(remote)
        else:
            await sftp.remove(remote)
        return {"ok": True}

    async def sftp_upload_local(self, tab_id: str, local_path: str, remote_dir: str) -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        sftp = await self._ensure_sftp(tab)
        src = Path(local_path).expanduser().resolve()
        if not src.is_file():
            raise ValueError(f"本地文件不存在：{src}")
        target_dir = remote_dir.strip() or tab.remote_cwd or "."
        resolved_dir = await sftp.realpath(target_dir)
        remote_file = posixpath.join(resolved_dir, src.name)
        await sftp.put(str(src), remote_file)
        return {"ok": True, "remote_path": remote_file, "size": src.stat().st_size}

    async def sftp_download_local(self, tab_id: str, remote_path: str, local_path: str) -> dict[str, Any]:
        tab = self.get_tab(tab_id)
        sftp = await self._ensure_sftp(tab)
        remote = remote_path.strip()
        if not remote:
            raise ValueError("请提供远程文件路径")
        dst = Path(local_path).expanduser().resolve()
        dst.parent.mkdir(parents=True, exist_ok=True)
        await sftp.get(remote, str(dst))
        return {"ok": True, "local_path": str(dst), "size": dst.stat().st_size}


class _MissingSecretError(Exception):
    def __init__(self, kind: str, message: str):
        super().__init__(message)
        self.kind = kind
        self.message = message
