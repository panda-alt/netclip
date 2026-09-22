"""系统托盘图标（纯 ctypes，**不依赖 pystray**）。

为什么自己写而不用 pystray
--------------------------
1. 这个项目的卖点之一就是"零依赖、复制过去就能跑"。为一个托盘图标引入
   pystray + Pillow 不划算（Pillow 是几十 MB）。
2. pystray 要求自己的 `run()` 跑在占据主线程的消息循环里，而我们**已经**有
   一个主线程消息循环（`__main__._main_loop`）。自己写可以直接把托盘窗口
   挂进那个循环，少一层线程和一个消息泵。
3. 图标是运行时用 GDI 画出来的（一个圆角方块 + 状态色 + 字母），
   不需要任何图片资源文件。

线程模型
--------
`Shell_NotifyIcon` 要求回调消息被某个窗口接收，而窗口必须有消息泵。
这里在**主线程**创建一个 message-only 窗口，并在主线程的消息循环里
（`__main__._main_loop`）把消息转给 `TrayWindow.handle_message()`。

所以：**tray 的所有公开方法都必须在主线程调用**。`Session` 的运行状态由
会话内部的线程更新，托盘只做只读轮询（通过配置的定时器）。
"""

from __future__ import annotations

import ctypes
import logging
from ctypes import wintypes
from dataclasses import dataclass
from typing import Callable, List, Optional, Sequence

from . import winapi as w
from .hooks import WNDCLASSEX

log = logging.getLogger("netclip.win.tray")

# --------------------------------------------------------------------- 菜单命令 ID


class Command:
    TOGGLE = 1
    RECAPTURE = 2
    OPEN_STAGING = 3
    OPEN_LOG = 4
    COPY_STATUS = 5
    QUIT = 6


#: 图标颜色（BGR）与形状。用颜色表达状态，不用去猜一个 16x16 的小字母。
COLOR_ACTIVE = (0x4C, 0xC7, 0x3F)  # 绿：已连通
COLOR_LOCAL = (0xB0, 0xB0, 0xB0)  # 灰：只监听，未连通
COLOR_REMOTE = (0x2C, 0xC7, 0xF0)  # 橙黄：光标在对端
COLOR_PAUSED = (0x3C, 0x3C, 0xE8)  # 红：已暂停


@dataclass
class TrayState:
    """托盘要展示的状态（由调用方填充）。"""

    enabled: bool = True
    remote: bool = False
    input_up: bool = False
    clip_up: bool = False
    file_up: bool = False
    peer: str = ""
    detail: str = ""

    def color(self) -> "tuple[int, int, int]":
        if not self.enabled:
            return COLOR_PAUSED
        if self.remote:
            return COLOR_REMOTE
        return COLOR_ACTIVE if self.input_up else COLOR_LOCAL

    def tooltip(self) -> str:
        if not self.enabled:
            head = "netclip：已暂停"
        elif self.remote:
            head = "netclip：光标在对端"
        elif self.input_up:
            head = "netclip：已连接"
        else:
            head = "netclip：等待对端"
        if self.peer:
            head += "（%s）" % self.peer
        channels = "".join(
            [
                "I" if self.input_up else "-",
                "C" if self.clip_up else "-",
                "F" if self.file_up else "-",
            ]
        )
        line2 = "通道 %s" % channels
        if self.detail:
            line2 += " | " + self.detail
        # 托盘 tooltip 有 127 字符上限，超了会被系统截断；自己先截干净
        return ("%s\n%s" % (head, line2))[:127]

    def menu_labels(self) -> "List[str]":
        return [
            "netclip %s" % ("（已暂停）" if not self.enabled else ("（光标在对端）" if self.remote else "（运行中）")),
            "暂停共享" if self.enabled else "恢复共享",
            "把光标拉回本机",
        ]


# --------------------------------------------------------------------- 图标绘制


class _IconInfo(ctypes.Structure):
    """`ICONINFO`：`CreateIconIndirect` 的入参。"""

    _fields_ = [
        ("fIcon", wintypes.BOOL),
        ("xHotspot", wintypes.DWORD),
        ("yHotspot", wintypes.DWORD),
        ("hbmMask", wintypes.HBITMAP),
        ("hbmColor", wintypes.HBITMAP),
    ]


def make_icon_hicon(color: "tuple[int, int, int]", size: int = 32, letter: str = "N") -> int:
    """用 GDI 画一个图标并返回 HICON。

    `color` 是 BGR 顺序（GDI 的 COLORREF 约定）。失败返回 0（调用方退回系统图标）。
    """
    hdc_screen = 0
    hdc_mem = 0
    hbm = 0
    old_bmp = 0
    font = 0
    info_ptr = ctypes.c_void_p()
    try:
        hdc_screen = w.user32.GetDC(None)
        if not hdc_screen:
            return 0
        hdc_mem = w.gdi32.CreateCompatibleDC(hdc_screen)
        if not hdc_mem:
            return 0

        info = w.BITMAPINFOHEADER()
        info.biSize = ctypes.sizeof(w.BITMAPINFOHEADER)
        info.biWidth = size
        info.biHeight = -size  # 负高度 = 自上而下，方便按行写像素
        info.biPlanes = 1
        info.biBitCount = 32
        info.biCompression = 0  # BI_RGB

        # 注意 HDC 句柄的类型：Windows 会用高地址（表现为很大的无符号数或负数）
        # 返回 GDI 句柄，所以这些函数的 restype 必须声明成 c_void_p，
        # 否则 ctypes 会尝试把 0xFFFF... 塞进 32 位 int 并抛 OverflowError。
        hbm = w.gdi32.CreateDIBSection(
            hdc_screen, ctypes.byref(info), 0, ctypes.byref(info_ptr), None, 0
        )
        if not hbm or not info_ptr:
            return 0
        old_bmp = w.gdi32.SelectObject(hdc_mem, hbm)

        # 直接往 DIB 里写像素比走 GDI 画刷更简单也更可控：
        # 一个圆角方块 + 白色描边 + 中间一个字母。
        buf = (ctypes.c_ubyte * (size * size * 4)).from_address(info_ptr.value)
        _paint_icon(buf, size, color)

        # 画字母
        lf = w.LOGFONTW()
        lf.lfHeight = -int(size * 0.62)
        lf.lfWeight = 700
        lf.lfCharSet = w.ANSI_CHARSET
        lf.lfQuality = w.DEFAULT_QUALITY
        lf.lfFaceName = "Segoe UI"
        font = w.gdi32.CreateFontIndirectW(ctypes.byref(lf))
        if font:
            old_font = w.gdi32.SelectObject(hdc_mem, font)
            w.gdi32.SetBkMode(hdc_mem, w.TRANSPARENT)
            w.gdi32.SetTextColor(hdc_mem, 0x00FFFFFF)  # 白字（COLORREF 是 BGR）
            rect = (ctypes.c_int * 4)(0, 0, size, size)
            w.user32.DrawTextW(hdc_mem, letter, -1, ctypes.byref(rect), w.DT_CENTER | w.DT_VCENTER | w.DT_SINGLELINE)
            w.gdi32.SelectObject(hdc_mem, old_font)

        # 用 ICONINFO 把 DIB 转成 HICON；掩码位图传同一个 DIB 表示"全用 alpha 通道"
        icon_info = _IconInfo()
        icon_info.fIcon = True
        icon_info.hbmMask = hbm
        icon_info.hbmColor = hbm
        hicon = w.user32.CreateIconIndirect(ctypes.byref(icon_info))
        if not hicon:
            log.debug("CreateIconIndirect 失败，将退回系统图标")
        return int(hicon or 0)
    except Exception:  # pragma: no cover - 图标只是外观，出错不该影响功能
        log.debug("绘制托盘图标失败", exc_info=True)
        return 0
    finally:
        if hdc_mem and old_bmp:
            w.gdi32.SelectObject(hdc_mem, old_bmp)
        if font:
            w.gdi32.DeleteObject(font)
        if hbm:
            w.gdi32.DeleteObject(hbm)
        if hdc_mem:
            w.gdi32.DeleteDC(hdc_mem)
        if hdc_screen:
            w.user32.ReleaseDC(None, hdc_screen)


def _paint_icon(buf, size: int, color: "tuple[int, int, int]") -> None:
    """把 buf 填成一个圆角方块（BGRA，自上而下）。"""
    b, g, r = color
    radius = max(2, size // 6)
    for y in range(size):
        for x in range(size):
            # 圆角：四个角上距离角点超过 radius 的像素透明
            dx = radius - x if x < radius else (x - (size - 1 - radius) if x > size - 1 - radius else 0)
            dy = radius - y if y < radius else (y - (size - 1 - radius) if y > size - 1 - radius else 0)
            inside = (dx * dx + dy * dy) <= radius * radius
            idx = (y * size + x) * 4
            if inside:
                buf[idx] = b
                buf[idx + 1] = g
                buf[idx + 2] = r
                buf[idx + 3] = 255
            else:
                buf[idx] = 0
                buf[idx + 1] = 0
                buf[idx + 2] = 0
                buf[idx + 3] = 0


# --------------------------------------------------------------------- 托盘窗口


class TrayWindow:
    """托盘图标 + 右键菜单。

    必须在主线程创建与销毁；`handle_message()` 由主线程消息循环调用。
    """

    #: 状态轮询间隔（毫秒）
    TIMER_ID = 0xC1
    TIMER_INTERVAL_MS = 800

    def __init__(
        self,
        get_state: Callable[[], TrayState],
        on_command: Callable[[int], None],
        title: str = "netclip",
        letter: str = "N",
    ) -> None:
        self.get_state = get_state
        self.on_command = on_command
        self.title = title
        self.letter = letter

        self.hwnd: Optional[int] = None
        self._hicon = 0
        self._owns_icon = False
        self._last_state: Optional[TrayState] = None
        self._last_icon_color: Optional[tuple] = None
        self._added = False
        self._menu: Optional[int] = None
        self._wnd_proc = w.WNDPROC(self._wnd_callback)
        self.available = True
        self.last_error = ""

    # ------------------------------------------------------------ 生命周期

    def create(self) -> bool:
        try:
            self.hwnd = self._create_window()
        except Exception as exc:
            self.available = False
            self.last_error = str(exc)
            log.warning("托盘窗口创建失败，托盘功能不可用: %s", exc)
            return False

        self._hicon = make_icon_hicon(self.get_state().color(), letter=self.letter)
        self._owns_icon = bool(self._hicon)
        if not self._hicon:
            self._hicon = int(w.user32.LoadIconW(None, ctypes.c_void_p(w.IDI_APPLICATION)) or 0)

        if not self._add_icon():
            self.available = False
            log.warning("Shell_NotifyIcon(NIM_ADD) 失败，托盘功能不可用")
            return False

        w.user32.SetTimer(self.hwnd, self.TIMER_ID, self.TIMER_INTERVAL_MS, None)
        self._refresh(force=True)
        log.info("托盘图标已就绪")
        return True

    def destroy(self) -> None:
        if self.hwnd:
            try:
                w.user32.KillTimer(self.hwnd, self.TIMER_ID)
            except Exception:  # pragma: no cover
                pass
        if self._added:
            self._notify_icon(w.NIM_DELETE, flags=0)
            self._added = False
        if self._hicon and self._owns_icon:
            try:
                w.user32.DestroyIcon(self._hicon)
            except Exception:  # pragma: no cover
                pass
        self._hicon = 0
        if self.hwnd:
            try:
                w.user32.DestroyWindow(self.hwnd)
            except Exception:  # pragma: no cover
                pass
            self.hwnd = None

    # ------------------------------------------------------------ 窗口

    def _create_window(self) -> int:
        hinstance = w.kernel32.GetModuleHandleW(None)
        class_name = "netclip_tray_window"
        wc = WNDCLASSEX()
        wc.cbSize = ctypes.sizeof(WNDCLASSEX)
        wc.lpfnWndProc = ctypes.cast(self._wnd_proc, ctypes.c_void_p)
        wc.hInstance = hinstance
        wc.lpszClassName = class_name
        atom = w.user32.RegisterClassExW(ctypes.byref(wc))
        if not atom and ctypes.get_last_error() not in (0, 1410):  # 1410 = 类已存在
            log.debug("RegisterClassExW(tray) 返回 %d", ctypes.get_last_error())

        hwnd = w.user32.CreateWindowExW(
            0, class_name, "netclip-tray", 0, 0, 0, 0, 0, w.HWND_MESSAGE, None, hinstance, None
        )
        if not hwnd:
            raise w.WinApiError(ctypes.get_last_error(), "CreateWindowExW(tray) 失败")
        return int(hwnd)

    def _wnd_callback(self, hwnd: int, msg: int, wparam: int, lparam: int) -> int:
        if msg == w.WM_TRAY_NOTIFY:
            event = int(lparam) & 0xFFFF
            self._on_tray_event(event)
            return 0
        if msg == w.WM_TIMER and int(wparam) == self.TIMER_ID:
            self._refresh()
            return 0
        if msg == w.WM_TRAY_UPDATE:
            self._refresh(force=True)
            return 0
        if msg == w.WM_TRAY_QUIT:
            self.destroy()
            w.user32.PostQuitMessage(0)
            return 0
        if msg == w.WM_DESTROY:
            w.user32.PostQuitMessage(0)
            return 0
        return int(w.user32.DefWindowProcW(hwnd, msg, wparam, lparam))

    def handle_message(self, msg: "w.MSG") -> bool:
        """主线程消息循环调用。返回 True 表示这条消息已被托盘的窗口过程处理。"""
        if self.hwnd is None or int(msg.hwnd or 0) != self.hwnd:
            return False
        w.user32.TranslateMessage(ctypes.byref(msg))
        w.user32.DispatchMessageW(ctypes.byref(msg))
        return True

    # ------------------------------------------------------------ 图标与提示

    def _notify_icon(self, message: int, flags: Optional[int] = None) -> bool:
        data = w.NOTIFYICONDATAW()
        data.cbSize = ctypes.sizeof(w.NOTIFYICONDATAW)
        data.hWnd = self.hwnd
        data.uID = 1
        if flags is None:
            flags = w.NIF_MESSAGE | w.NIF_ICON | w.NIF_TIP
        data.uFlags = flags
        data.uCallbackMessage = w.WM_TRAY_NOTIFY
        data.hIcon = self._hicon
        data.szTip = self.get_state().tooltip()[:127]
        return bool(w.shell32.Shell_NotifyIconW(message, ctypes.byref(data)))

    def _add_icon(self) -> bool:
        ok = self._notify_icon(w.NIM_ADD)
        self._added = ok
        return ok

    def _refresh(self, force: bool = False) -> None:
        state = self.get_state()
        if not force and state == self._last_state:
            return
        self._last_state = state

        if state.color() != self._last_icon_color:
            new_icon = make_icon_hicon(state.color(), letter=self.letter)
            if new_icon:
                if self._hicon and self._owns_icon:
                    try:
                        w.user32.DestroyIcon(self._hicon)
                    except Exception:  # pragma: no cover
                        pass
                self._hicon = new_icon
                self._owns_icon = True
                self._last_icon_color = state.color()
        if self._added:
            self._notify_icon(w.NIM_MODIFY)

    def notify(self, title: str, text: str, level: str = "info") -> bool:
        """弹一个气泡通知。托盘不可用时返回 False。

        用于替代"弹模态对话框问用户" —— 后台常驻程序不该抢焦点。
        """
        if not self._added or self.hwnd is None:
            return False

        if level == "error":
            info_flags = w.NIIF_ERROR
        elif level in ("warn", "warning"):
            info_flags = w.NIIF_WARNING
        else:
            info_flags = w.NIIF_INFO

        data = w.NOTIFYICONDATAW()
        data.cbSize = ctypes.sizeof(w.NOTIFYICONDATAW)
        data.hWnd = self.hwnd
        data.uID = 1
        data.uFlags = w.NIF_INFO
        data.szInfo = str(text)[:255]
        data.szInfoTitle = str(title)[:63]
        data.dwInfoFlags = info_flags
        data.hIcon = self._hicon
        return bool(w.shell32.Shell_NotifyIconW(w.NIM_MODIFY, ctypes.byref(data)))

    # ------------------------------------------------------------ 菜单

    def _on_tray_event(self, event: int) -> None:
        if event in (w.WM_RBUTTONUP, w.WM_CONTEXTMENU):
            self._show_menu()
        elif event == w.WM_LBUTTONDBLCLK:
            self.on_command(Command.TOGGLE)

    def _show_menu(self) -> None:
        state = self.get_state()
        labels = state.menu_labels()

        menu = w.user32.CreatePopupMenu()
        if not menu:
            return
        try:
            # 第一项是纯状态展示，用 ID 0 + 灰色表示不可点
            w.user32.AppendMenuW(menu, w.MF_STRING | w.MF_DISABLED, 0, labels[0])
            w.user32.AppendMenuW(menu, w.MF_SEPARATOR, 0, None)
            w.user32.AppendMenuW(menu, w.MF_STRING, Command.TOGGLE, labels[1])
            w.user32.AppendMenuW(menu, w.MF_STRING, Command.RECAPTURE, labels[2])
            w.user32.AppendMenuW(menu, w.MF_SEPARATOR, 0, None)
            w.user32.AppendMenuW(menu, w.MF_STRING, Command.OPEN_STAGING, "打开接收目录")
            w.user32.AppendMenuW(menu, w.MF_STRING, Command.OPEN_LOG, "打开日志")
            w.user32.AppendMenuW(menu, w.MF_STRING, Command.COPY_STATUS, "复制状态到剪贴板")
            w.user32.AppendMenuW(menu, w.MF_SEPARATOR, 0, None)
            w.user32.AppendMenuW(menu, w.MF_STRING, Command.QUIT, "退出 netclip")

            # 必须先把我们的窗口设为前台，否则点菜单外面菜单不会消失
            w.user32.SetForegroundWindow(self.hwnd)
            pt = w.POINT()
            w.user32.GetCursorPos(ctypes.byref(pt))
            cmd = w.user32.TrackPopupMenu(
                menu,
                w.TPM_RIGHTBUTTON | w.TPM_RETURNCMD | w.TPM_NONOTIFY,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            )
            if cmd:
                self.on_command(int(cmd))
        finally:
            w.user32.DestroyMenu(menu)


__all__ = ["Command", "TrayState", "TrayWindow", "make_icon_hicon"]
