"""Conservative read-only command rules and file-change previews."""

import difflib
import hashlib
import re
import shlex
from pathlib import Path


_SENSITIVE_DIRS = {".workbench", ".git", ".conda", ".venv"}
_SENSITIVE_PREFIXES = ("id_rsa", "id_ed25519", "sessions.db")
_SENSITIVE_SUFFIXES = {".pem", ".key", ".p12", ".pfx", ".db", ".sqlite", ".sqlite3"}


def is_sensitive_path(root, candidate):
    """Return True for credential, key, database, or internal state paths."""
    if root is None:
        return False
    try:
        base = Path(root).resolve()
        path = Path(candidate)
        resolved = (path if path.is_absolute() else base / path).resolve()
        rel = resolved.relative_to(base)
    except (OSError, RuntimeError, ValueError):
        return True
    for part in rel.parts:
        low = part.lower()
        if low in _SENSITIVE_DIRS:
            return True
        if low.startswith(".env") and low != ".env.example":
            return True
        if low.startswith(_SENSITIVE_PREFIXES) or Path(low).suffix in _SENSITIVE_SUFFIXES:
            return True
    return False


def is_read_only_command(command, shell, root=None):
    if not isinstance(command, str) or not command.strip() or re.search(r"[;&|<>`$\r\n(){}@]", command):
        return False
    try:
        # PowerShell does not treat backslashes as escapes. POSIX parsing would
        # turn ..\..\private.txt into ....private.txt and hide path traversal.
        args = shlex.split(command, posix=shell != "powershell")
        if shell == "powershell":
            args = [arg[1:-1] if len(arg) >= 2 and arg[0] == arg[-1] and arg[0] in "\"'" else arg
                    for arg in args]
    except ValueError:
        return False
    if not args or any(arg.startswith(("--pre", "--exec", "-Command", "-EncodedCommand")) for arg in args):
        return False
    name = args[0].lower()
    if root is not None:
        for value in args[1:]:
            if value.startswith("~") or any(character in value for character in "*?[]"):
                return False
            if value.startswith("-"):
                if ":" in value or "=" in value:
                    return False
                continue
            if value.isdecimal():
                continue
            candidate = Path(value)
            if ":" in value and not candidate.is_absolute():
                return False
            candidate = (candidate if candidate.is_absolute() else Path(root) / candidate).resolve()
            if not candidate.is_relative_to(Path(root).resolve()) or is_sensitive_path(root, candidate):
                return False
    if shell == "powershell":
        no_args = {"get-location", "get-date", "whoami", "hostname"}
        readers = {"get-childitem", "get-item", "get-content", "test-path"}
        if name in no_args:
            return len(args) == 1
        allowed_flags = {"-literalpath", "-path", "-force", "-name", "-file", "-directory", "-recurse",
                         "-depth", "-raw", "-totalcount", "-tail", "-encoding"}
        return name in readers and all(not arg.startswith("-") or arg.lower() in allowed_flags for arg in args[1:])
    if name in {"pwd", "whoami", "hostname"}:
        return len(args) == 1
    flags = {
        "ls": {"-l", "-a", "-la", "-al", "-h", "-lh", "-lah", "-F", "--"},
        "cat": {"-n", "-b", "-s", "-A", "--"}, "head": {"-n", "-c", "--"},
        "tail": {"-n", "-c", "--"}, "wc": {"-l", "-w", "-m", "-c", "-L", "--"},
        "stat": {"-c", "--format", "--file-system", "-f", "--"},
        "file": {"-b", "--brief", "-i", "--mime", "--mime-type", "--"},
        "uname": {"-a", "-s", "-r", "-m", "-n", "-v", "-p", "-i", "-o"},
    }
    return name in flags and all(not arg.startswith("-") or arg in flags[name] for arg in args[1:])


def resolve_file(root, value):
    if not isinstance(value, str) or not value or "\\" in value or ":" in value:
        raise ValueError("请使用项目内的虚拟路径")
    path = (Path(root) / value.lstrip("/")).resolve()
    if not path.is_relative_to(Path(root).resolve()):
        raise ValueError("路径超出工作区")
    return path


def needs_file_review(root, name, args):
    try:
        path = resolve_file(root, args.get("file_path", ""))
        relative = path.relative_to(Path(root).resolve())
    except (OSError, ValueError):
        return True
    # New analysis artifacts can be written directly; edits and overwrites are reviewed.
    return name != "write_file" or path.exists() or not relative.parts or relative.parts[0] != "results"


def file_preview(root, name, args):
    path = resolve_file(root, args.get("file_path", ""))
    old = ""
    if path.exists():
        if not path.is_file() or path.stat().st_size > 128 * 1024:
            return f"{name}: {args.get('file_path')}\n文件较大或不是普通文本文件，请核对拟议参数。"
        old = path.read_text(encoding="utf-8", errors="replace")
    if name == "write_file":
        new = args.get("content", "")
    else:
        target, replacement = args.get("old_string", ""), args.get("new_string", "")
        if not target or target not in old:
            return f"{name}: {args.get('file_path')}\n原字符串未找到，请核对修改参数。"
        new = old.replace(target, replacement, -1 if args.get("replace_all") else 1)
    diff = "".join(difflib.unified_diff(old.splitlines(keepends=True), new.splitlines(keepends=True),
                                    fromfile=str(args.get("file_path")) + "（修改前）",
                                    tofile=str(args.get("file_path")) + "（修改后）"))
    return f"{name}: {args.get('file_path')}\n{diff[:12000]}" + ("\n…差异预览已截断" if len(diff) > 12000 else "")


def file_fingerprint(root, value):
    path = resolve_file(root, value)
    if not path.exists():
        return None
    if path.is_file() and path.stat().st_size <= 128 * 1024:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    stat = path.stat()
    return f"{stat.st_size}:{stat.st_mtime_ns}"


APPROVAL_MODES = {"default", "ask", "read_only"}
READ_ONLY_TOOLS = {
    "query_object", "angular_separation", "altitude_azimuth", "search_arxiv", "search_ads",
    "search_context", "decompress", "ask_user", "ssh_read", "ls", "read_file", "glob", "grep",
    "list_skills", "load_skill", "read_skill_resource", "delegate_literature", "verify_evidence",
    "list_experiments", "read_experiment", "check_reproduction", "read_memory_source", "write_todos",
}


def read_only_tool(root, name, args):
    if name in {"run_powershell", "run_bash"}:
        return is_read_only_command(args.get("command"), "powershell" if name == "run_powershell" else "bash", root)
    return name in READ_ONLY_TOOLS


def _blocked_fs_call(root, name, args):
    if name not in {"read_file", "write_file", "edit_file", "ls", "glob", "grep"}:
        return False
    for key in ("file_path", "path"):
        value = args.get(key)
        if isinstance(value, str) and value.strip():
            candidate = Path(root) / value.lstrip("/")
            if is_sensitive_path(root, candidate):
                return True
    return False


def permission_middleware(root, mode):
    """Enforce the selected policy and block sensitive credential/state files."""
    from langchain.agents.middleware import AgentMiddleware
    from langchain_core.messages import ToolMessage

    if mode not in APPROVAL_MODES:
        raise ValueError("未知审批模式")

    class Permissions(AgentMiddleware):
        def wrap_tool_call(self, request, handler):
            call = request.tool_call
            if _blocked_fs_call(root, call["name"], call["args"]):
                return ToolMessage(content="拒绝访问受保护的敏感或内部状态路径。",
                                   tool_call_id=call["id"], name=call["name"], status="error")
            if mode == "read_only" and not read_only_tool(root, call["name"], call["args"]):
                return ToolMessage(content="当前为只读模式，此操作未执行。请改用只读工具。",
                                   tool_call_id=call["id"], name=call["name"], status="error")
            return handler(request)

        async def awrap_tool_call(self, request, handler):
            call = request.tool_call
            if _blocked_fs_call(root, call["name"], call["args"]):
                return ToolMessage(content="拒绝访问受保护的敏感或内部状态路径。",
                                   tool_call_id=call["id"], name=call["name"], status="error")
            if mode == "read_only" and not read_only_tool(root, call["name"], call["args"]):
                return ToolMessage(content="当前为只读模式，此操作未执行。请改用只读工具。",
                                   tool_call_id=call["id"], name=call["name"], status="error")
            return await handler(request)

    return Permissions()


def restricted_filesystem_backend(root_dir):
    """FilesystemBackend that hides and blocks credential/key/state paths."""
    from deepagents.backends import FilesystemBackend
    from deepagents.backends.protocol import EditResult, GlobResult, GrepResult, LsResult, ReadResult, WriteResult

    class RestrictedFilesystemBackend(FilesystemBackend):
        def _blocked(self, key):
            if not isinstance(key, str):
                return False
            try:
                resolved = self._resolve_path(key)
            except (OSError, RuntimeError, ValueError):
                return False
            return is_sensitive_path(self.cwd, resolved)

        def ls(self, path: str) -> LsResult:
            if self._blocked(path):
                return LsResult(error=f"Path '{path}': permission_denied", entries=None)
            res = super().ls(path)
            if res.entries is not None:
                res = LsResult(error=res.error, entries=[
                    entry for entry in res.entries if not self._blocked(entry.get("path"))
                ])
            return res

        def read(self, file_path: str, offset: int = 0, limit: int = 2000) -> ReadResult:
            if self._blocked(file_path):
                return ReadResult(error=f"拒绝访问受保护的敏感路径: {file_path}")
            return super().read(file_path, offset, limit)

        def write(self, file_path: str, content: str) -> WriteResult:
            if self._blocked(file_path):
                return WriteResult(error=f"拒绝写入受保护的敏感路径: {file_path}")
            return super().write(file_path, content)

        def edit(self, file_path: str, old_string: str, new_string: str, replace_all: bool = False) -> EditResult:
            if self._blocked(file_path):
                return EditResult(error=f"拒绝修改受保护的敏感路径: {file_path}")
            return super().edit(file_path, old_string, new_string, replace_all)

        def glob(self, pattern: str, path: str | None = None) -> GlobResult:
            if path and self._blocked(path):
                return GlobResult(error=f"拒绝访问受保护的敏感路径: {path}")
            res = super().glob(pattern, path)
            if res.matches is not None:
                res = GlobResult(
                    error=res.error,
                    matches=[m for m in res.matches if not self._blocked(m.get("path"))],
                    truncated=res.truncated,
                    truncation_reason=res.truncation_reason,
                )
            return res

        def grep(self, pattern: str, path: str | None = None, glob: str | None = None, *,
                 max_count: int | None = None, context_lines: int = 0) -> GrepResult:
            if path and self._blocked(path):
                return GrepResult(error=f"拒绝访问受保护的敏感路径: {path}")
            res = super().grep(pattern, path, glob, max_count=max_count, context_lines=context_lines)
            if res.matches is not None:
                res = GrepResult(
                    error=res.error,
                    matches=[m for m in res.matches if not self._blocked(m.get("path"))],
                    truncated=res.truncated,
                )
            return res

        async def agrep(self, pattern: str, path: str | None = None, glob: str | None = None, *,
                        max_count: int | None = None, context_lines: int = 0) -> GrepResult:
            if path and self._blocked(path):
                return GrepResult(error=f"拒绝访问受保护的敏感路径: {path}")
            res = await super().agrep(pattern, path, glob, max_count=max_count, context_lines=context_lines)
            if res.matches is not None:
                res = GrepResult(
                    error=res.error,
                    matches=[m for m in res.matches if not self._blocked(m.get("path"))],
                    truncated=res.truncated,
                )
            return res

    return RestrictedFilesystemBackend(root_dir=root_dir, virtual_mode=True)


def interrupt_config(root, mode="default", tool_names=()):
    if mode not in APPROVAL_MODES:
        raise ValueError("未知审批模式")
    if mode == "read_only":
        return {}
    if mode == "ask":
        # ask_user and the web advisor already have their own explicit interrupts.
        names = set(tool_names) | {"ls", "read_file", "glob", "grep", "write_file", "edit_file", "write_todos"}
        return {name: {"allowed_decisions": DEFAULT} for name in names - {"ask_user", "ask_web_advisor"}}

    def shell_review(shell):
        return lambda request: not is_read_only_command(request.tool_call["args"].get("command"), shell, root)

    def file_rule(name):
        def description(tool_call, state, runtime):
            try:
                return file_preview(root, name, tool_call["args"])
            except (OSError, ValueError) as exc:
                return f"{name}: {tool_call['args']}\n无法预览：{exc}"
        return {"allowed_decisions": ["approve", "edit", "reject"],
                "when": lambda request: needs_file_review(root, name, request.tool_call["args"]),
                "description": description}

    return {"run_powershell": {"allowed_decisions": DEFAULT, "when": shell_review("powershell")},
            "run_bash": {"allowed_decisions": DEFAULT, "when": shell_review("bash")},
            "write_file": file_rule("write_file"), "edit_file": file_rule("edit_file")}


DEFAULT = ["approve", "edit", "reject"]
