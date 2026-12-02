"""统一解析「本项目使用哪个浏览器内核」。

工作台应用窗口与网页顾问共用同一个浏览器选择：优先显式配置，其次按
体积从小到大查找（Chromium 各分支 → Chrome → Edge）。Edge 排最后，
它捆绑的后台服务最多、常驻内存最高。
"""

import os
import shutil
from pathlib import Path

# 按「内核体积/后台负担」由小到大排列的常见安装位置。
# 项目自带的便携内核装在这里，优先命中：
APP_DATA_BROWSERS = Path(os.environ.get("LOCALAPPDATA", "")) / "astro-agent" / "browsers"


def _portable_browsers():
    """扫描 .workbench 外置便携内核目录：%LOCALAPPDATA%\\astro-agent\\browsers\\<名字>\\**\\chrome.exe"""
    found = []
    if not APP_DATA_BROWSERS.is_dir():
        return found
    for entry in sorted(APP_DATA_BROWSERS.iterdir()):
        if not entry.is_dir():
            continue
        for name in ("chrome.exe", "thorium.exe", "brave.exe"):
            matches = sorted(entry.rglob(name))
            if matches:
                found.append(matches[0])
                break
    return found


def candidates():
    """候选浏览器路径，按优先级从高到低。"""
    paths = []
    paths.extend(_portable_browsers())
    local, program, program86 = (os.environ.get("LOCALAPPDATA", ""),
                                 os.environ.get("ProgramFiles", r"C:\Program Files"),
                                 os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"))
    for base in (
        Path(r"C:\Program Files\Thorium\Application\thorium.exe"),
        Path(local) / "Thorium/Application/thorium.exe",
        Path(program) / "Chromium/Application/chrome.exe",
        Path(local) / "Chromium/Application/chrome.exe",
        Path(local) / "ungoogled-chromium/Application/chrome.exe",
        Path(program86) / "Microsoft/Edge/Application/msedge.exe",
        Path(program) / "Microsoft/Edge/Application/msedge.exe",
        Path(program) / "Google/Chrome/Application/chrome.exe",
        Path(program86) / "Google/Chrome/Application/chrome.exe",
        Path(local) / "Google/Chrome/Application/chrome.exe",
    ):
        paths.append(base)
    return paths


def resolve(root=None, explicit=None):
    """返回浏览器可执行文件路径；找不到返回 None。

    优先级：explicit 参数 → ASTRO_APP_BROWSER / ASTRO_BROWSER 环境变量
    → 设置文件里的 web_advisor.browser_path → 自动查找。
    """
    for value in (explicit,
                  os.environ.get("ASTRO_APP_BROWSER"),
                  os.environ.get("ASTRO_BROWSER")):
        if value and Path(value).is_file():
            return str(Path(value))
    if root is not None:
        try:
            from workbench_settings import WorkbenchSettings

            configured = WorkbenchSettings(root).load().get("web_advisor", {}).get("browser_path")
        except (ValueError, OSError, ImportError):
            configured = None
        if configured and Path(configured).is_file():
            return configured
    for path in candidates():
        if path.is_file():
            return str(path)
    found = shutil.which("chromium") or shutil.which("google-chrome")
    return found or None