"""Self-check diagnostics (--doctor) for ports, Python deps, endpoints, SSH keys, and SQLite stores."""

from __future__ import annotations

import importlib
import json
import os
import socket
import sqlite3
import stat
import sys
from contextlib import closing
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit

import requests

from shell_env import ShellUnavailable, pwsh
from storage_base import connect_sqlite

ROOT = Path(__file__).resolve().parent

REQUIRED_MODULES = (
    "langchain",
    "langchain_core",
    "langchain_openai",
    "langgraph",
    "deepagents",
    "aiohttp",
    "pydantic",
    "astropy",
    "asyncssh",
    "keyring",
    "yaml",
)


def _check_port(port: int) -> dict[str, Any]:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.settimeout(0.5)
        in_use = sock.connect_ex(("127.0.0.1", port)) == 0
    return {
        "name": "port_127_0_0_1",
        "status": "warn" if in_use else "ok",
        "detail": f"127.0.0.1:{port} 已被占用（可能已有工作台实例在运行）" if in_use else f"127.0.0.1:{port} 空闲可用",
    }


def _check_python_deps() -> dict[str, Any]:
    missing = []
    for mod in REQUIRED_MODULES:
        try:
            importlib.import_module(mod)
        except Exception:  # noqa: BLE001 - Module initialization can raise arbitrary errors.
            missing.append(mod)
    if missing:
        return {"name": "python_dependencies", "status": "fail", "detail": f"缺少依赖: {', '.join(missing)}"}
    return {
        "name": "python_dependencies",
        "status": "ok",
        "detail": f"Python {sys.version_info.major}.{sys.version_info.minor}.{sys.version_info.micro} 与 {len(REQUIRED_MODULES)} 个核心库就绪",
    }


def _check_pwsh() -> dict[str, Any]:
    try:
        exe = pwsh()
        return {"name": "powershell_7", "status": "ok", "detail": f"pwsh 就绪: {exe}"}
    except ShellUnavailable as exc:
        return {"name": "powershell_7", "status": "warn", "detail": f"未检测到 PowerShell 7 (pwsh): {exc}"}


def _check_sqlite_stores(root: Path) -> list[dict[str, Any]]:
    candidates = [root / "sessions.db"]
    workbench = root / ".workbench"
    if workbench.is_dir():
        candidates.extend(sorted(workbench.glob("*.db")))
    results: list[dict[str, Any]] = []
    for db_path in candidates:
        if not db_path.exists():
            continue
        try:
            with closing(connect_sqlite(db_path, row_factory=None, read_only=True)) as conn:
                rows = conn.execute("PRAGMA quick_check").fetchall()
            messages = [str(r[0]) for r in rows if r]
            ok = messages == ["ok"]
            results.append({
                "name": f"sqlite:{db_path.name}",
                "status": "ok" if ok else "fail",
                "detail": "quick_check ok" if ok else "; ".join(messages),
            })
        except (OSError, sqlite3.Error, ValueError) as exc:
            results.append({"name": f"sqlite:{db_path.name}", "status": "fail", "detail": str(exc)})
    if not results:
        results.append({"name": "sqlite_stores", "status": "ok", "detail": "尚未生成本地数据库文件"})
    return results


def _check_json_and_models(root: Path, *, probe_endpoints: bool = False) -> list[dict[str, Any]]:
    results: list[dict[str, Any]] = []
    settings_path = root / ".workbench" / "settings.json"
    models: dict[str, dict[str, Any]] = {}
    if settings_path.is_file():
        try:
            data = json.loads(settings_path.read_text(encoding="utf-8"))
            models = data.get("models", {}) if isinstance(data, dict) else {}
            results.append({"name": "settings_json", "status": "ok", "detail": f"settings.json 有效（{len(models)} 个模型档案）"})
        except (OSError, ValueError, TypeError) as exc:
            results.append({"name": "settings_json", "status": "fail", "detail": f"settings.json 解析失败: {exc}"})
    else:
        results.append({"name": "settings_json", "status": "ok", "detail": "未生成 settings.json（首次启动将从 .env 初始化）"})

    bad_urls = []
    probed = []
    for name, prof in models.items():
        url = prof.get("base_url") or ""
        if not url:
            continue
        parsed = urlsplit(url)
        if parsed.scheme not in {"http", "https"} or not parsed.hostname:
            bad_urls.append(f"{name}={url}")
        elif probe_endpoints:
            probe_url = url.rstrip("/") + "/models"
            try:
                headers = {}
                key = prof.get("api_key")
                if key and key != "not-needed":
                    headers["Authorization"] = f"Bearer {key}"
                resp = requests.get(probe_url, headers=headers, timeout=2.5)
                probed.append(f"{name}:HTTP {resp.status_code}")
            except requests.RequestException as exc:
                probed.append(f"{name}:unreachable({type(exc).__name__})")
    if bad_urls:
        results.append({"name": "model_endpoints", "status": "fail", "detail": f"无效模型 URL: {', '.join(bad_urls)}"})
    elif probe_endpoints and probed:
        results.append({"name": "model_endpoints", "status": "ok", "detail": "连通性探测: " + ", ".join(probed)})
    else:
        results.append({"name": "model_endpoints", "status": "ok", "detail": f"已校验 {len(models)} 个模型配置格式"})
    return results


def _check_ssh_keys(root: Path) -> dict[str, Any]:
    ssh_json = root / ".workbench" / "ssh.json"
    if not ssh_json.is_file():
        return {"name": "ssh_profiles_and_keys", "status": "ok", "detail": "未配置本地 SSH 档案"}
    try:
        doc = json.loads(ssh_json.read_text(encoding="utf-8"))
        profiles = doc.get("profiles", []) if isinstance(doc, dict) else []
        warnings = []
        for p in profiles:
            key_path = p.get("key_path") or ""
            if not key_path:
                continue
            kp = Path(os.path.expanduser(key_path))
            if not kp.is_file():
                warnings.append(f"{p.get('name', '?')}: 私钥不存在 ({key_path})")
            elif os.name != "nt":
                mode = stat.S_IMODE(kp.stat().st_mode)
                if mode & 0o077:
                    warnings.append(f"{p.get('name', '?')}: 私钥权限过宽 ({oct(mode)}，建议 chmod 600)")
        if warnings:
            return {"name": "ssh_profiles_and_keys", "status": "warn", "detail": "; ".join(warnings)}
        return {"name": "ssh_profiles_and_keys", "status": "ok", "detail": f"SSH 档案与密钥检查通过（{len(profiles)} 项）"}
    except (OSError, ValueError, TypeError, AttributeError) as exc:
        return {"name": "ssh_profiles_and_keys", "status": "fail", "detail": f"ssh.json 读取失败: {exc}"}


def run_doctor(root: str | Path = ROOT, *, port: int = 8765, probe_endpoints: bool = False) -> dict[str, Any]:
    """Run non-destructive environment, storage, dependency, and SSH health checks."""
    target = Path(root).resolve()
    checks = [
        _check_python_deps(),
        _check_pwsh(),
        _check_port(port),
        *_check_sqlite_stores(target),
        *_check_json_and_models(target, probe_endpoints=probe_endpoints),
        _check_ssh_keys(target),
    ]
    failed = any(item["status"] == "fail" for item in checks)
    warned = any(item["status"] == "warn" for item in checks)
    return {
        "ok": not failed,
        "overall": "fail" if failed else ("warn" if warned else "ok"),
        "workspace": str(target),
        "checks": checks,
    }


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    as_json = "--json" in args
    probe = "--probe" in args
    port = 8765
    if "--port" in args:
        idx = args.index("--port")
        if idx + 1 < len(args) and args[idx + 1].isdigit():
            port = int(args[idx + 1])
    report = run_doctor(ROOT, port=port, probe_endpoints=probe)
    if as_json:
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        print(f"=== Astro Agent Doctor ({report['overall'].upper()}) ===")
        for item in report["checks"]:
            tag = {"ok": "[OK]  ", "warn": "[WARN]", "fail": "[FAIL]"}[item["status"]]
            print(f"{tag} {item['name']}: {item['detail']}")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
