"""WindTerm-style SSH profile, snippet, terminal WebSocket, and SFTP HTTP routes."""

from __future__ import annotations

import asyncio
import base64
import json
from contextlib import suppress

from aiohttp import WSMsgType, web


def register_ssh_routes(routes: web.RouteTableDef, ssh_store, ssh_manager, *, audit=None) -> None:
    def _audit(action: str, target: str, outcome: str = "executed", *, category: str = "sftp", summary: str = "", metadata=None) -> None:
        if audit is not None:
            audit.record(
                category=category,
                action=action,
                target=target,
                outcome=outcome,
                summary=summary,
                metadata=metadata or {},
            )
    @routes.get("/api/ssh/state")
    async def ssh_state(request):
        state = await asyncio.to_thread(ssh_store.list_state)
        state["tabs"] = ssh_manager.list_tabs()
        return web.json_response(state)

    @routes.post("/api/ssh/profiles")
    async def ssh_upsert_profile(request):
        try:
            payload = await request.json()
            profile = await asyncio.to_thread(ssh_store.upsert_profile, payload)
            state = await asyncio.to_thread(ssh_store.list_state)
            state["tabs"] = ssh_manager.list_tabs()
            return web.json_response({"profile": profile, "state": state})
        except (ValueError, RuntimeError, OSError) as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/profiles/import-config")
    async def ssh_import_config(request):
        try:
            result = await asyncio.to_thread(ssh_store.import_openssh_config)
            result["state"]["tabs"] = ssh_manager.list_tabs()
            return web.json_response(result)
        except (ValueError, OSError) as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/profiles/{pid}/delete")
    async def ssh_delete_profile(request):
        pid = request.match_info["pid"]
        removed = await asyncio.to_thread(ssh_store.delete_profile, pid)
        if not removed:
            raise web.HTTPNotFound(text="SSH 档案不存在")
        state = await asyncio.to_thread(ssh_store.list_state)
        state["tabs"] = ssh_manager.list_tabs()
        return web.json_response({"ok": True, "state": state})

    @routes.post("/api/ssh/snippets")
    async def ssh_upsert_snippet(request):
        try:
            payload = await request.json()
            snippet = await asyncio.to_thread(ssh_store.upsert_snippet, payload)
            state = await asyncio.to_thread(ssh_store.list_state)
            state["tabs"] = ssh_manager.list_tabs()
            return web.json_response({"snippet": snippet, "state": state})
        except (ValueError, OSError) as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/snippets/{sid}/delete")
    async def ssh_delete_snippet(request):
        sid = request.match_info["sid"]
        removed = await asyncio.to_thread(ssh_store.delete_snippet, sid)
        if not removed:
            raise web.HTTPNotFound(text="命令片段不存在")
        state = await asyncio.to_thread(ssh_store.list_state)
        state["tabs"] = ssh_manager.list_tabs()
        return web.json_response({"ok": True, "state": state})

    @routes.post("/api/ssh/tabs/open")
    async def ssh_open_tab(request):
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise ValueError("请求格式无效")
            tab = await ssh_manager.open_tab(payload)
            _audit("open_tab", f"{tab.get('user', '')}@{tab.get('host', '')}:{tab.get('port', 22)}", category="ssh_terminal", summary=tab.get("title", ""))
            return web.json_response({"tab": tab, "tabs": ssh_manager.list_tabs()})
        except (ValueError, TypeError, LookupError) as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/tabs/{tab_id}/reconnect")
    async def ssh_reconnect_tab(request):
        tab_id = request.match_info["tab_id"]
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise ValueError("请求格式无效")
            tab = await ssh_manager.reconnect_tab(
                tab_id,
                password=payload.get("password"),
                passphrase=payload.get("passphrase"),
                remember=bool(payload.get("remember", False)),
                cols=payload.get("cols"),
                rows=payload.get("rows"),
            )
            return web.json_response({"tab": tab, "tabs": ssh_manager.list_tabs()})
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except (ValueError, TypeError, RuntimeError) as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/tabs/{tab_id}/trust-host")
    async def ssh_trust_host(request):
        tab_id = request.match_info["tab_id"]
        try:
            tab = await ssh_manager.trust_host_and_reconnect(tab_id)
            _audit("trust_host", f"{tab.get('host', '')}:{tab.get('port', 22)}", category="ssh_terminal", summary="TOFU 信任主机公钥并重连")
            return web.json_response({"tab": tab, "tabs": ssh_manager.list_tabs()})
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except (ValueError, OSError) as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/tabs/{tab_id}/close")
    async def ssh_close_tab(request):
        tab_id = request.match_info["tab_id"]
        await ssh_manager.close_tab(tab_id)
        return web.json_response({"ok": True, "tabs": ssh_manager.list_tabs()})

    @routes.get("/api/ssh/tabs/{tab_id}/sftp/list")
    async def ssh_sftp_list(request):
        tab_id = request.match_info["tab_id"]
        try:
            result = await ssh_manager.sftp_list(tab_id, request.query.get("path", ""))
            return web.json_response(result)
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except Exception as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.get("/api/ssh/tabs/{tab_id}/sftp/preview")
    async def ssh_sftp_preview(request):
        tab_id = request.match_info["tab_id"]
        try:
            result = await ssh_manager.sftp_preview(tab_id, request.query.get("path", ""))
            return web.json_response(result)
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except Exception as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/tabs/{tab_id}/sftp/write")
    async def ssh_sftp_write(request):
        tab_id = request.match_info["tab_id"]
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise ValueError("请求格式无效")
            result = await ssh_manager.sftp_write(tab_id, payload.get("path", ""), payload.get("content", ""))
            _audit("sftp_write", payload.get("path", ""), metadata={"tab_id": tab_id})
            return web.json_response(result)
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except Exception as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/tabs/{tab_id}/sftp/mkdir")
    async def ssh_sftp_mkdir(request):
        tab_id = request.match_info["tab_id"]
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise ValueError("请求格式无效")
            result = await ssh_manager.sftp_mkdir(tab_id, payload.get("path", ""))
            _audit("sftp_mkdir", payload.get("path", ""), metadata={"tab_id": tab_id})
            return web.json_response(result)
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except Exception as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/tabs/{tab_id}/sftp/rename")
    async def ssh_sftp_rename(request):
        tab_id = request.match_info["tab_id"]
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise ValueError("请求格式无效")
            result = await ssh_manager.sftp_rename(tab_id, payload.get("old_path", ""), payload.get("new_path", ""))
            _audit("sftp_rename", f"{payload.get('old_path', '')} -> {payload.get('new_path', '')}", metadata={"tab_id": tab_id})
            return web.json_response(result)
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except Exception as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/tabs/{tab_id}/sftp/delete")
    async def ssh_sftp_delete(request):
        tab_id = request.match_info["tab_id"]
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise ValueError("请求格式无效")
            result = await ssh_manager.sftp_delete(tab_id, payload.get("path", ""), is_dir=bool(payload.get("is_dir", False)))
            _audit("sftp_delete", payload.get("path", ""), metadata={"tab_id": tab_id, "is_dir": bool(payload.get("is_dir", False))})
            return web.json_response(result)
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except Exception as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/tabs/{tab_id}/sftp/upload-local")
    async def ssh_sftp_upload_local(request):
        tab_id = request.match_info["tab_id"]
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise ValueError("请求格式无效")
            result = await ssh_manager.sftp_upload_local(tab_id, payload.get("local_path", ""), payload.get("remote_dir", ""))
            _audit("sftp_upload", f"{payload.get('local_path', '')} -> {payload.get('remote_dir', '')}", metadata={"tab_id": tab_id})
            return web.json_response(result)
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except Exception as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.post("/api/ssh/tabs/{tab_id}/sftp/download-local")
    async def ssh_sftp_download_local(request):
        tab_id = request.match_info["tab_id"]
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise ValueError("请求格式无效")
            result = await ssh_manager.sftp_download_local(tab_id, payload.get("remote_path", ""), payload.get("local_path", ""))
            _audit("sftp_download", f"{payload.get('remote_path', '')} -> {payload.get('local_path', '')}", metadata={"tab_id": tab_id})
            return web.json_response(result)
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except Exception as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.get("/api/ssh/ws/{tab_id}")
    async def ssh_ws(request):
        tab_id = request.match_info["tab_id"]
        try:
            tab = ssh_manager.get_tab(tab_id)
        except KeyError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        socket = web.WebSocketResponse(heartbeat=20, max_msg_size=2 * 1024 * 1024)
        await socket.prepare(request)
        queue: asyncio.Queue = asyncio.Queue(maxsize=256)
        tab.subscribers.add(queue)
        snapshot = base64.b64encode(tab.snapshot_bytes()).decode("ascii")
        await socket.send_json({"kind": "snapshot", "tab": tab.to_public(), "data_b64": snapshot})

        async def writer():
            try:
                while not socket.closed:
                    event = await queue.get()
                    await socket.send_json(event)
                    if event.get("kind") == "closed":
                        break
            except (asyncio.CancelledError, ConnectionError):
                pass

        writer_task = asyncio.create_task(writer())
        try:
            async for msg in socket:
                if msg.type != WSMsgType.TEXT:
                    continue
                try:
                    data = json.loads(msg.data)
                except ValueError:
                    continue
                if not isinstance(data, dict):
                    continue
                kind = data.get("kind")
                if kind == "input":
                    text = data.get("data", "")
                    if isinstance(text, str) and text:
                        with suppress(ValueError):
                            await ssh_manager.send_input(tab_id, text)
                elif kind == "resize":
                    cols = data.get("cols")
                    rows = data.get("rows")
                    if isinstance(cols, int) and isinstance(rows, int):
                        with suppress(KeyError):
                            await ssh_manager.resize(tab_id, cols, rows)
                elif kind == "ping":
                    await socket.send_json({"kind": "pong"})
        except ConnectionError:
            pass
        finally:
            tab.subscribers.discard(queue)
            writer_task.cancel()
            with suppress(asyncio.CancelledError, Exception):
                await writer_task
            await socket.close()
        return socket
