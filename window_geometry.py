"""Lightweight, windowed launch geometry (no GUI framework imports)."""

import os


DEFAULT_WORK_AREA = (0, 0, 1366, 768)

# 设计基准：与 DeepSeek Harness 的默认窗口一致（Electron 1280x820）。
# 窗口按这个宽高比等比缩放，所以不同屏幕上版式比例一致。
DESIGN_SIZE = (1280, 820)
# 相对「可用工作区」的填充上限：等比缩放时取两者中更紧的那个，
# 因此窗口一定能完整放进工作区并留出桌面边距。
FILL_RATIO = (0.90, 0.90)
# 极窄屏幕上的下限；不会超过工作区本身。
MIN_SIZE = (900, 600)


def window_bounds(work_area):
    """Return centered (x, y, width, height) in desktop logical coordinates.

    Width and height keep DESIGN_SIZE's aspect ratio, scaled to the monitor's
    work area (which excludes the taskbar), then centered. Because the scale is
    min(width_fit, height_fit), the window always fits inside the work area with
    a visible margin, on both small laptops and large 4K panels.
    """
    left, top, right, bottom = work_area
    available_width, available_height = right - left, bottom - top
    if available_width <= 0 or available_height <= 0:
        raise ValueError("Screen work area must have positive dimensions")

    base_width, base_height = DESIGN_SIZE
    scale = min(available_width * FILL_RATIO[0] / base_width,
                available_height * FILL_RATIO[1] / base_height)
    width = max(1, round(base_width * scale))
    height = max(1, round(base_height * scale))

    # 下限只在小屏幕上生效，且永远不超出可用区域。
    if width < MIN_SIZE[0] and MIN_SIZE[0] <= available_width:
        width = MIN_SIZE[0]
        height = max(1, round(width * base_height / base_width))
    if height < MIN_SIZE[1] and MIN_SIZE[1] <= available_height:
        height = MIN_SIZE[1]
        width = max(1, round(height * base_width / base_height))
    width = min(width, available_width)
    height = min(height, available_height)

    return (left + (available_width - width) // 2,
            top + (available_height - height) // 2, width, height)


def _windows_work_area():
    import ctypes
    from ctypes import wintypes

    class MonitorInfo(ctypes.Structure):
        _fields_ = [("cbSize", wintypes.DWORD), ("rcMonitor", wintypes.RECT),
                    ("rcWork", wintypes.RECT), ("dwFlags", wintypes.DWORD)]

    user32 = ctypes.WinDLL("user32", use_last_error=True)
    user32.GetCursorPos.argtypes = [ctypes.POINTER(wintypes.POINT)]
    user32.GetCursorPos.restype = wintypes.BOOL
    user32.MonitorFromPoint.argtypes = [wintypes.POINT, wintypes.DWORD]
    user32.MonitorFromPoint.restype = wintypes.HANDLE
    user32.GetMonitorInfoW.argtypes = [wintypes.HANDLE, ctypes.POINTER(MonitorInfo)]
    user32.GetMonitorInfoW.restype = wintypes.BOOL
    user32.SystemParametersInfoW.argtypes = [wintypes.UINT, wintypes.UINT, ctypes.c_void_p, wintypes.UINT]
    user32.SystemParametersInfoW.restype = wintypes.BOOL

    # Edge's geometry switches use logical pixels. Query in that coordinate
    # space; changing only this thread avoids altering the server's DPI mode.
    set_context = getattr(user32, "SetThreadDpiAwarenessContext", None)
    previous = None
    if set_context is not None:
        set_context.argtypes = [wintypes.HANDLE]
        set_context.restype = wintypes.HANDLE
        previous = set_context(-1)  # DPI_AWARENESS_CONTEXT_UNAWARE
    try:
        cursor = wintypes.POINT()
        user32.GetCursorPos(ctypes.byref(cursor))
        monitor = user32.MonitorFromPoint(cursor, 2)  # MONITOR_DEFAULTTONEAREST
        info = MonitorInfo()
        info.cbSize = ctypes.sizeof(info)
        if monitor and user32.GetMonitorInfoW(monitor, ctypes.byref(info)):
            area = info.rcWork
        else:
            area = wintypes.RECT()
            if not user32.SystemParametersInfoW(48, 0, ctypes.byref(area), 0):
                raise OSError("Cannot query desktop work area")
        return area.left, area.top, area.right, area.bottom
    finally:
        if previous:
            set_context(previous)


def launch_bounds():
    """Prefer the cursor's monitor; use conservative bounds if detection fails."""
    if os.name == "nt":
        try:
            return window_bounds(_windows_work_area())
        except (OSError, AttributeError, ValueError):
            pass
    return window_bounds(DEFAULT_WORK_AREA)
