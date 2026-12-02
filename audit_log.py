"""Append-only local Audit Log (.workbench/audit.jsonl) with secret redaction and rollback hints."""

from __future__ import annotations

import json
import os
import threading
import uuid
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from skill_store import no_links
from web_advisor import check_text

MAX_AUDIT_BYTES = 2 * 1024 * 1024
KEEP_RECENT_ON_ROTATE = 1000
_WRITE_LOCK = threading.Lock()


def _utc_now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds")


def rollback_hint_for(
    category: str,
    action: str,
    target: str,
    metadata: dict[str, Any] | None = None,
) -> str:
    """Return a concise snapshot/rollback suggestion for mutating or destructive actions."""
    act = (action or "").lower()
    tgt = (target or "").lower()
    if category == "sftp":
        if "delete" in act:
            return "远端 SFTP 删除不可直接撤销；重要数据请在删除前下载本地快照或确认远端集群有定时快照。"
        if "write" in act or "upload" in act:
            return "远端覆盖写前建议先保留 .bak 副本或使用 git/版本控制追踪远端目录。"
        if "rename" in act:
            return "可通过 SFTP 再次重命名还原路径；注意检查依赖旧路径的任务脚本。"
        return ""
    if category == "shell":
        if any(tok in tgt for tok in ("rm ", "remove-item", "del ", "rmdir", "git reset", "git clean", "scancel", "kill ")):
            return "高风险命令：建议先用 `git status` / 备份副本确认范围，已提交源码可用 `git checkout -- <path>` 回滚。"
        if any(tok in tgt for tok in ("set-content", "out-file", "> ", "pip install", "conda install")):
            return "涉及环境或文件覆写：建议先查看工作区 Git 差异或保留环境导出 (`conda list --explicit`)。"
        return "可在活动日志对照工具参数，必要时通过 Git 或 .workbench 历史版本回溯。"
    if category == "fs":
        if "delete" in act or "write" in act or "edit" in act:
            return "文件变更可通过 `git diff` / `git checkout -- <file>`（已跟踪文件）或事前备份还原。"
    if category == "settings":
        return "设置已以原子替换保存至 .workbench/settings.json；可在设置面板手动恢复或参考 .env。"
    if category == "ssh_terminal":
        return "远程交互命令已进入终端会话；远端改动需在目标主机结合备份或版本库回滚。"
    return ""


def _scrub_value(text: str, extra_secrets: list[str] | None = None) -> str:
    value = str(text or "")
    for secret in extra_secrets or ():
        if isinstance(secret, str) and len(secret) >= 8 and secret in value:
            value = value.replace(secret, "[REDACTED]")
    try:
        # Re-use redaction check to strip embedded secrets if present
        redacted, _hits = check_text(value, extra_secrets or [])
        return redacted
    except TypeError:
        return value
    except Exception:
        return value


class AuditLog:
    """Thread-safe JSONL audit recorder for agent/workbench mutating actions."""

    def __init__(self, root: str | Path):
        self.root = Path(root).resolve()
        self.path = self.root / ".workbench" / "audit.jsonl"

    def _safe_path(self) -> Path:
        no_links(self.path.parent, self.root).mkdir(parents=True, exist_ok=True)
        return no_links(self.path, self.root)

    def record(
        self,
        *,
        category: str,
        action: str,
        target: str,
        outcome: str,
        mode: str = "",
        session_id: str = "",
        summary: str = "",
        rollback_hint: str | None = None,
        metadata: dict[str, Any] | None = None,
        secrets: list[str] | None = None,
    ) -> dict[str, Any]:
        hint = rollback_hint if rollback_hint is not None else rollback_hint_for(category, action, target, metadata)
        entry = {
            "id": uuid.uuid4().hex[:12],
            "ts": _utc_now(),
            "category": str(category or "other")[:40],
            "action": str(action or "")[:120],
            "target": _scrub_value(str(target or ""), secrets)[:500],
            "outcome": str(outcome or "executed")[:40],
            "mode": str(mode or "")[:24],
            "session_id": str(session_id or "")[:64],
            "summary": _scrub_value(str(summary or ""), secrets)[:600],
            "rollback_hint": str(hint or "")[:400],
            "metadata": metadata or {},
        }
        line = json.dumps(entry, ensure_ascii=False, separators=(",", ":")) + "\n"
        with _WRITE_LOCK:
            target_file = self._safe_path()
            if target_file.exists() and target_file.stat().st_size > MAX_AUDIT_BYTES:
                lines = target_file.read_text(encoding="utf-8", errors="replace").splitlines()
                kept = "\n".join(lines[-KEEP_RECENT_ON_ROTATE:]) + "\n" if lines else ""
                target_file.write_text(kept, encoding="utf-8", newline="\n")
            with open(target_file, "a", encoding="utf-8", newline="\n") as handle:
                handle.write(line)
                handle.flush()
                os.fsync(handle.fileno())
        return entry

    def recent(self, *, limit: int = 100, category: str | None = None) -> list[dict[str, Any]]:
        target_file = self.root / ".workbench" / "audit.jsonl"
        if not target_file.is_file():
            return []
        no_links(target_file, self.root)
        bounded = max(1, min(int(limit), 500))
        items: list[dict[str, Any]] = []
        with _WRITE_LOCK:
            lines = target_file.read_text(encoding="utf-8", errors="replace").splitlines()
        for raw in reversed(lines):
            if not raw.strip():
                continue
            try:
                row = json.loads(raw)
            except ValueError:
                continue
            if category and row.get("category") != category:
                continue
            items.append(row)
            if len(items) >= bounded:
                break
        return items
