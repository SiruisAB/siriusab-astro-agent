"""Experiment tracking & provenance HTTP routes."""

from __future__ import annotations

import asyncio

from aiohttp import web

from experiment_store import ExperimentChanged
from experiment_store import digest as experiment_digest
from experiment_store import encoded as experiment_json


def register_experiment_routes(routes: web.RouteTableDef, running, experiments, stores, read_mode) -> None:
    def experiment_owner(request):
        mode = read_mode(request)
        sid = request.query.get("sid", "")
        if sid and not stores[mode].get_title(sid):
            raise web.HTTPNotFound(text="实验所属会话不存在")
        scope = request.query.get("scope", "session")
        if scope not in {"session", "project"}:
            raise web.HTTPBadRequest(text="实验范围不正确")
        return mode, sid, scope == "project"

    def experiment_error(exc):
        if isinstance(exc, LookupError):
            return web.HTTPNotFound(text=str(exc))
        if isinstance(exc, ExperimentChanged):
            return web.HTTPConflict(text=str(exc))
        return web.HTTPBadRequest(text=str(exc))

    def experiment_response(request, record):
        if request.query.get("display") == "1":
            spec, outcome = record["spec"], record["outcome"]
            display = {field: experiment_json(spec[field]) for field in ("parameters", "units", "seed")}
            if outcome:
                display["metrics"] = experiment_json(outcome["metrics"])
            record = {**record, "display": display}
        return web.json_response(record)

    @routes.get("/api/experiments")
    async def experiment_list(request):
        mode, sid, all_project = experiment_owner(request)
        return web.json_response(await asyncio.to_thread(experiments.list, mode, sid, all_project=all_project))

    @routes.post("/api/experiments")
    async def experiment_create(request):
        mode, sid, _ = experiment_owner(request)
        if running.locked():
            raise web.HTTPConflict(text="请先结束当前任务，再冻结实验基线")
        try:
            payload = await request.json()
            if not isinstance(payload, dict) or set(payload) - {"spec", "parent_id", "request_id"}:
                raise ValueError("实验创建格式不正确")
            identifier = payload.get("request_id")
            if not isinstance(identifier, str) or not 1 <= len(identifier) <= 64 or not all(c.isalnum() or c in "_-" for c in identifier):
                raise ValueError("需要有效的实验创建标识")
            parent = payload.get("parent_id")
            if parent is not None and not isinstance(parent, str):
                raise ValueError("父实验标识不正确")
            async with running:
                result = await asyncio.to_thread(
                    experiments.create,
                    payload.get("spec"),
                    mode,
                    sid,
                    parent_id=parent,
                    operation_key=experiment_digest(["ui", mode, sid, identifier]),
                )
            return experiment_response(request, result)
        except (ValueError, LookupError, OSError) as exc:
            raise experiment_error(exc) from exc

    @routes.get("/api/experiments/{eid}")
    async def experiment_detail(request):
        mode, sid, all_project = experiment_owner(request)
        try:
            result = await asyncio.to_thread(experiments.get, request.match_info["eid"], mode, sid, all_project=all_project)
            return experiment_response(request, result)
        except (ValueError, LookupError, OSError) as exc:
            raise experiment_error(exc) from exc

    @routes.get("/api/experiments/{eid}/check")
    async def experiment_check(request):
        mode, sid, all_project = experiment_owner(request)
        try:
            return web.json_response(await asyncio.to_thread(experiments.check, request.match_info["eid"], mode, sid, all_project=all_project))
        except (ValueError, LookupError, OSError) as exc:
            raise experiment_error(exc) from exc

    @routes.get("/api/experiments/{eid}/export")
    async def experiment_export(request):
        mode, sid, all_project = experiment_owner(request)
        try:
            identifier = request.match_info["eid"]
            blob = await asyncio.to_thread(experiments.export, identifier, mode, sid, all_project=all_project)
            return web.Response(
                body=blob,
                content_type="application/zip",
                headers={"Content-Disposition": f'attachment; filename="experiment-{identifier}.zip"'},
            )
        except (ValueError, LookupError, OSError) as exc:
            raise experiment_error(exc) from exc

    @routes.post("/api/experiments/{eid}/{action:start|finish}")
    async def experiment_update(request):
        mode, sid, _ = experiment_owner(request)
        if running.locked():
            raise web.HTTPConflict(text="请先结束当前任务，再登记实验状态")
        try:
            payload = await request.json()
            if not isinstance(payload, dict) or set(payload) - {"revision", "acknowledged", "result"} or payload.get("acknowledged") is not True:
                raise ValueError("需要明确确认此操作仅登记状态，不执行或停止实验进程")
            async with running:
                args = (request.match_info["eid"], mode, sid, payload.get("revision"))
                result = (
                    await asyncio.to_thread(experiments.start, *args)
                    if request.match_info["action"] == "start"
                    else await asyncio.to_thread(experiments.finish, *args, payload.get("result"))
                )
            return experiment_response(request, result)
        except (ValueError, LookupError, OSError) as exc:
            raise experiment_error(exc) from exc
