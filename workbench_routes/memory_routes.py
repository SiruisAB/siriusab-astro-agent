"""Memory, knowledge, subagent, and web-advisor HTTP routes."""

from __future__ import annotations

import asyncio
import json

from aiohttp import ClientError, web

from chatstore import ChatHistoryChanged
from knowledge_store import KnowledgeChanged
from memory_retrieval import MemorySearch, resolve_source
from web_advisor import secret_values
from web_browser import UserActionRequired
from web_browser_controls import collect_job, view_job


def register_memory_routes(
    routes: web.RouteTableDef,
    *,
    running,
    browser_controls,
    tasks,
    knowledge,
    subagents,
    web_advisors,
    stores,
    read_mode,
    modes,
) -> None:
    def memory_owner(request):
        mode, sid = read_mode(request), request.match_info["sid"]
        store = stores[mode]
        if not store.get_title(sid):
            raise web.HTTPNotFound(text="会话不存在")
        return mode, sid, store

    def memory_page(request):
        try:
            offset = int(request.query.get("offset", "0"))
            limit = int(request.query.get("limit", "50"))
            if offset < 0 or not 1 <= limit <= 100:
                raise ValueError()
            return {"offset": offset, "limit": limit}
        except ValueError as exc:
            raise web.HTTPBadRequest(text="无效的原文分页参数") from exc

    @routes.get("/api/sessions/{sid}/memory")
    async def memory_state(request):
        _, sid, store = memory_owner(request)
        return web.json_response(await asyncio.to_thread(store.memory_state, sid))

    @routes.get("/api/sessions/{sid}/memory/search")
    async def memory_search(request):
        _, sid, store = memory_owner(request)
        try:
            return web.json_response(
                await asyncio.to_thread(
                    MemorySearch(store).search,
                    sid,
                    request.query.get("q", ""),
                    historical=request.query.get("history") == "1",
                )
            )
        except (ValueError, TypeError) as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.get("/api/sessions/{sid}/memory/source")
    async def memory_source(request):
        _, sid, store = memory_owner(request)
        try:
            return web.json_response(await asyncio.to_thread(resolve_source, store, sid, request.query.get("ref", "")))
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except ValueError as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    def ensure_memory_idle(mode, sid):
        record = tasks.get(mode, sid)
        if record and record["status"] in {"running", "waiting"}:
            raise KnowledgeChanged("请先完成或放弃待处理任务，再更改科研知识或重建索引。")

    @routes.post("/api/sessions/{sid}/memory/reindex")
    async def memory_reindex(request):
        mode, sid, store = memory_owner(request)
        try:
            if running.locked():
                raise KnowledgeChanged("工作台正在处理任务，请稍后重建索引。")

            def rebuild():
                with tasks.execution_lock():
                    ensure_memory_idle(mode, sid)
                    return MemorySearch(store).rebuild(sid)

            async with running:
                return web.json_response(await asyncio.to_thread(rebuild))
        except KnowledgeChanged as exc:
            raise web.HTTPConflict(text=str(exc)) from exc
        except ValueError as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.get("/api/sessions/{sid}/knowledge")
    async def list_knowledge(request):
        mode, sid, _ = memory_owner(request)
        return web.json_response(await asyncio.to_thread(knowledge.list, mode, sid))

    @routes.get("/api/sessions/{sid}/subagents")
    async def list_subagents(request):
        mode, sid, _ = memory_owner(request)
        return web.json_response(await asyncio.to_thread(subagents.list, mode, sid))

    @routes.get("/api/sessions/{sid}/web-advisors")
    async def web_advisor_jobs(request):
        mode, sid, _ = memory_owner(request)
        return web.json_response(await asyncio.to_thread(web_advisors.list, mode, sid))

    @routes.get("/api/web-advisors/locks")
    async def web_advisor_locks(request):
        return web.json_response(await asyncio.to_thread(web_advisors.list_locks))

    async def _do_resolve_web_advisor(request, *, by_id: bool):
        try:
            data = await request.json()
            if (
                not isinstance(data, dict)
                or set(data) != {"verified"}
                or type(data.get("verified")) is not bool
                or data["verified"] is not True
            ):
                raise ValueError("请明确确认已经核实网页；解除队列不会重发")
            if running.locked():
                raise ValueError("请先结束或放弃当前工作台任务，再核实并解除网页队列")
            jid = request.match_info["jid"]
            if by_id:
                result = await asyncio.to_thread(web_advisors.resolve_by_id, jid)
            else:
                mode, sid, _ = memory_owner(request)
                result = await asyncio.to_thread(web_advisors.resolve, mode, sid, jid)
            return web.json_response(result)
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except (ValueError, TypeError) as exc:
            raise web.HTTPConflict(text=str(exc)) from exc

    async def _do_collect_web_advisor(request, *, by_id: bool):
        try:
            data = await request.json()
        except (ValueError, UnicodeError):
            raise web.HTTPBadRequest(text="读取网页回复需要有效 JSON 确认") from None
        if not isinstance(data, dict) or set(data) != {"confirmed"} or data["confirmed"] is not True:
            raise web.HTTPBadRequest(text="需要明确确认从当前任务标签页只读读取回复")
        if running.locked():
            raise web.HTTPConflict(text="请先结束或放弃当前工作台任务，再读取并保存网页回复")
        jid = request.match_info["jid"]
        try:
            if by_id:
                job = await asyncio.to_thread(web_advisors.get_by_id, jid)
            else:
                mode, sid, _ = memory_owner(request)
                job = await asyncio.to_thread(web_advisors.get, mode, sid, jid)
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        if browser_controls.locked():
            raise web.HTTPTooManyRequests(text="浏览器画面正在读取，请稍后再试")
        async with browser_controls:
            try:
                extracted = await collect_job(job)
            except UserActionRequired as exc:
                raise web.HTTPConflict(text=str(exc)) from None
            except (ClientError, OSError, RuntimeError, ValueError, KeyError, TypeError):
                raise web.HTTPServiceUnavailable(
                    text="无法从该官网标签页读取回复；请检查浏览器、CDP 地址或标签页是否仍打开。没有重新发送任务。"
                ) from None
        try:
            if by_id:
                updated = await asyncio.to_thread(
                    web_advisors.collect_reply_by_id,
                    jid,
                    extracted["answer"],
                    url=extracted.get("url", ""),
                    secrets=secret_values(),
                )
            else:
                updated = await asyncio.to_thread(
                    web_advisors.collect_reply,
                    job["mode"],
                    job["sid"],
                    jid,
                    extracted["answer"],
                    url=extracted.get("url", ""),
                    secrets=secret_values(),
                )
            target_store = stores.get(updated["mode"])
            if target_store is not None:
                from langchain_core.messages import AIMessage
                await asyncio.to_thread(
                    target_store.archive_messages,
                    updated["sid"],
                    [AIMessage(content=json.dumps(updated["report"], ensure_ascii=False), additional_kwargs={"retrieval_context": True, "web_advisor_context": True})],
                    run_id=updated["job_id"],
                    thread_id=f"web-{updated['job_id']}",
                    kind="web_advisor_collected",
                )
            return web.json_response({"status": "collected", "message": updated["report"]["message"], "job": updated})
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except (ValueError, TypeError) as exc:
            raise web.HTTPConflict(text=str(exc)) from exc

    @routes.post("/api/web-advisors/{jid}/resolve")
    async def resolve_web_advisor_global(request):
        return await _do_resolve_web_advisor(request, by_id=True)

    @routes.post("/api/web-advisors/{jid}/collect")
    async def collect_web_advisor_global(request):
        return await _do_collect_web_advisor(request, by_id=True)

    @routes.get("/api/sessions/{sid}/web-advisors/{jid}")
    async def web_advisor_report(request):
        mode, sid, _ = memory_owner(request)
        try:
            return web.json_response(await asyncio.to_thread(web_advisors.get, mode, sid, request.match_info["jid"]))
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc

    @routes.post("/api/sessions/{sid}/web-advisors/{jid}/{action:preview|focus}")
    async def web_advisor_view(request):
        mode, sid, _ = memory_owner(request)
        try:
            data = await request.json()
        except (ValueError, UnicodeError):
            raise web.HTTPBadRequest(text="官网查看操作需要有效 JSON 确认") from None
        if not isinstance(data, dict) or set(data) != {"confirmed"} or data["confirmed"] is not True:
            raise web.HTTPBadRequest(text="需要明确确认查看此任务的官网画面或切换标签页")
        try:
            job = await asyncio.to_thread(web_advisors.get, mode, sid, request.match_info["jid"])
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        if browser_controls.locked():
            raise web.HTTPTooManyRequests(text="浏览器画面正在读取，请稍后再试")
        async with browser_controls:
            try:
                return web.json_response(await view_job(job, focus=request.match_info["action"] == "focus"))
            except UserActionRequired as exc:
                raise web.HTTPConflict(text=str(exc)) from None
            except (ClientError, OSError, RuntimeError, ValueError, KeyError, TypeError):
                raise web.HTTPServiceUnavailable(
                    text="无法读取该任务的官网标签页；请检查浏览器、CDP 地址或标签页是否仍打开。没有重新发送任务。"
                ) from None

    @routes.post("/api/sessions/{sid}/web-advisors/{jid}/resolve")
    async def resolve_web_advisor(request):
        return await _do_resolve_web_advisor(request, by_id=False)

    @routes.post("/api/sessions/{sid}/web-advisors/{jid}/collect")
    async def collect_web_advisor(request):
        return await _do_collect_web_advisor(request, by_id=False)

    @routes.get("/api/sessions/{sid}/subagents/{jid}")
    async def subagent_report(request):
        mode, sid, _ = memory_owner(request)
        try:
            result = await asyncio.to_thread(subagents.get, mode, sid, request.match_info["jid"])
            return web.json_response(result)
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc

    @routes.post("/api/sessions/{sid}/knowledge")
    async def save_knowledge(request):
        mode, sid, _ = memory_owner(request)
        try:
            data = await request.json()
            if not isinstance(data, dict):
                raise TypeError("知识条目请求无效")
            if running.locked():
                raise KnowledgeChanged("工作台正在处理任务，请稍后更改科研知识。")

            def save():
                with tasks.execution_lock():
                    if any(tasks.active(item) for item in modes):
                        raise KnowledgeChanged("有待处理任务，请先完成或放弃任务，再更改科研知识。")
                    if data.get("action") == "toggle":
                        knowledge.toggle(data.get("entry_id"), data.get("revision"), data.get("enabled"))
                    elif data.get("action") == "save":
                        knowledge.save(
                            {**data, "source_mode": data.get("source_mode", mode), "source_session": data.get("source_session", sid)}
                        )
                    else:
                        raise ValueError("未知的知识操作")

            async with running:
                await asyncio.to_thread(save)
                return web.json_response(await asyncio.to_thread(knowledge.list, mode, sid))
        except KnowledgeChanged as exc:
            raise web.HTTPConflict(text=str(exc)) from exc
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except (ValueError, TypeError) as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc

    @routes.get("/api/sessions/{sid}/memory/originals")
    async def memory_originals(request):
        _, sid, store = memory_owner(request)
        try:
            return web.json_response(await asyncio.to_thread(store.original_page, sid, **memory_page(request)))
        except ValueError as exc:
            raise web.HTTPConflict(text=str(exc)) from exc

    @routes.get("/api/sessions/{sid}/memory/versions/{vid}")
    async def memory_version(request):
        _, sid, store = memory_owner(request)
        try:
            return web.json_response(await asyncio.to_thread(store.memory_version, sid, request.match_info["vid"], **memory_page(request)))
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except ValueError as exc:
            raise web.HTTPConflict(text=str(exc)) from exc

    @routes.get("/api/sessions/{sid}/memory/blocks/{bid}")
    async def memory_block(request):
        _, sid, store = memory_owner(request)
        try:
            return web.json_response(await asyncio.to_thread(store.memory_block, sid, request.match_info["bid"]))
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except ValueError as exc:
            raise web.HTTPConflict(text=str(exc)) from exc

    @routes.post("/api/sessions/{sid}/memory")
    async def change_memory(request):
        mode, sid, store = memory_owner(request)
        try:
            data = await request.json()
            if not isinstance(data, dict) or not isinstance(data.get("token"), dict):
                raise TypeError("缺少摘要版本校验信息")
            vid = data.get("version_id")
            if vid is not None and not isinstance(vid, str):
                raise ValueError("无效的摘要版本")
            if running.locked():
                raise ChatHistoryChanged("工作台正在处理任务，请等待本轮结束后再更改摘要。")

            def change():
                with tasks.execution_lock():
                    record = tasks.get(mode, sid)
                    if record and record["status"] in {"running", "waiting"}:
                        raise ChatHistoryChanged("请先完成或放弃待处理任务，再更改摘要。")
                    if data.get("action") == "edit" and vid:
                        store.revise_memory(sid, vid, data.get("summary"), data["token"])
                    elif data.get("action") == "restore":
                        store.restore_memory(sid, vid, data["token"])
                    else:
                        raise ValueError("未知的摘要操作")

            async with running:
                await asyncio.to_thread(change)
                return web.json_response(await asyncio.to_thread(store.memory_state, sid))
        except LookupError as exc:
            raise web.HTTPNotFound(text=str(exc)) from exc
        except ChatHistoryChanged as exc:
            raise web.HTTPConflict(text=str(exc)) from exc
        except (ValueError, TypeError) as exc:
            raise web.HTTPBadRequest(text=str(exc)) from exc
