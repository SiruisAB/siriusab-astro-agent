"""统一解析本机 shell 可执行文件。

项目约定：本机一律使用 PowerShell 7（pwsh），不使用 Windows PowerShell 5.1。
5.1 会在无 BOM 的 .ps1 上按 ANSI 解码（中文注释直接破坏解析），
且语法/编码行为都与 7 有差异，所以这里不做静默回落——找不到就明确报错。
"""

import os
import shutil
from pathlib import Path

PWSH_CANDIDATES = (
    r"C:\Program Files\PowerShell\7\pwsh.exe",
    r"C:\Program Files\PowerShell\7-preview\pwsh.exe",
    r"C:\Program Files (x86)\PowerShell\7\pwsh.exe",
)


class ShellUnavailable(RuntimeError):
    """本机缺少约定的 shell。"""


def pwsh() -> str:
    """返回 PowerShell 7 可执行文件路径；找不到时抛 ShellUnavailable。"""
    found = shutil.which("pwsh") or shutil.which("pwsh.exe")
    if found:
        return found
    for candidate in PWSH_CANDIDATES:
        if os.path.isfile(candidate):
            return candidate
    local = Path(os.environ.get("LOCALAPPDATA", "")) / "Microsoft" / "WindowsApps" / "pwsh.exe"
    if local.is_file():
        return str(local)
    raise ShellUnavailable(
        "未找到 PowerShell 7（pwsh）。本项目统一使用 PowerShell 7，"
        "不回落 Windows PowerShell 5.1；请先安装：winget install --id Microsoft.PowerShell"
    )