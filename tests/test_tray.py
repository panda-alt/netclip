"""托盘相关的单元测试。

**不创建真实托盘图标** —— 那会在测试机上留下图标、并且依赖桌面会话。
真实托盘由 `python -m netclip.selftest tray` 手测覆盖。

这里测的是两件容易出错的事：
  1. 状态 -> 提示文本/图标颜色的映射（用户看到的东西）；
  2. 菜单命令 -> 会话动作的分发（点了菜单到底做了没做）。
"""

from __future__ import annotations

import sys

import pytest

from netclip.win.tray import (
    COLOR_ACTIVE,
    COLOR_LOCAL,
    COLOR_PAUSED,
    COLOR_REMOTE,
    Command,
    TrayState,
)

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="托盘只支持 Windows")


# --------------------------------------------------------------------- 状态映射


def test_default_state_is_waiting():
    state = TrayState()
    assert "等待对端" in state.tooltip()
    assert state.color() == COLOR_LOCAL


def test_connected_state_is_green():
    state = TrayState(input_up=True, clip_up=True, file_up=True, peer="desk-b")
    text = state.tooltip()
    assert "已连接" in text
    assert "desk-b" in text
    assert "I" in text and "C" in text and "F" in text
    assert state.color() == COLOR_ACTIVE


def test_remote_state_is_highlighted():
    """光标在对端是最需要一眼看出来的状态 —— 用户会疑惑"鼠标怎么不动了"。"""
    state = TrayState(input_up=True, remote=True)
    assert "光标在对端" in state.tooltip()
    assert state.color() == COLOR_REMOTE


def test_paused_state_wins_over_others():
    """暂停的优先级最高：即使通道还连着、光标还在对端，也要显示成暂停。"""
    state = TrayState(enabled=False, input_up=True, remote=True)
    assert "已暂停" in state.tooltip()
    assert state.color() == COLOR_PAUSED


def test_channel_indicators_show_missing_channels():
    state = TrayState(input_up=True, clip_up=False, file_up=True)
    text = state.tooltip()
    assert "I-F" in text


def test_detail_line_is_appended():
    state = TrayState(input_up=True, detail="剪贴板 ↑3 ↓1")
    assert "剪贴板 ↑3 ↓1" in state.tooltip()


def test_tooltip_respects_127_char_limit():
    """系统托盘提示框上限是 127 个字符，超了会被截断；我们自己先截干净，
    避免出现半个汉字或者半个状态词。"""
    state = TrayState(input_up=True, peer="x" * 200, detail="y" * 200)
    assert len(state.tooltip()) <= 127


def test_menu_labels_reflect_state():
    assert TrayState(enabled=True).menu_labels()[1] == "暂停共享"
    assert TrayState(enabled=False).menu_labels()[1] == "恢复共享"
    assert "运行中" in TrayState(enabled=True).menu_labels()[0]
    assert "已暂停" in TrayState(enabled=False).menu_labels()[0]
    assert "对端" in TrayState(enabled=True, remote=True).menu_labels()[0]


# --------------------------------------------------------------------- 命令分发


class FakeRouter:
    def __init__(self):
        self.enabled = True
        self.mode = type("M", (), {"value": "local"})()
        self.toggles = 0
        self.recaptures = 0

    def toggle_enabled(self):
        self.toggles += 1
        self.enabled = not self.enabled
        return self.enabled

    def recapture(self, reason=""):
        self.recaptures += 1


class FakeManager:
    def __init__(self):
        self.state = type("S", (), {"peer_name": "desk-b"})()
        self._up = {"input": True, "clip": True, "file": False}

    def is_up(self, name):
        return self._up.get(name, False)


class FakeStaging:
    root = "C:/nonexistent-staging-root-for-test"
    peer = "peer"


class FakeFiles:
    def __init__(self):
        self.staging = FakeStaging()
        self.stats = {"sent_files": 2, "recv_files": 1}

    def status(self):
        return "files-status"


class FakeClipboardSync:
    def __init__(self):
        self.stats = {"sent": 3, "recv": 1}

    def status(self):
        return "clip-status"


class FakeSession:
    def __init__(self):
        self.router = FakeRouter()
        self.manager = FakeManager()
        self.files = FakeFiles()
        self.clipboard_sync = FakeClipboardSync()
        self.stopped = 0

    def toggle(self):
        return self.router.toggle_enabled()

    def recapture(self):
        self.router.recapture("tray")

    def status(self):
        return "session-status"

    def stopping(self):
        return False


class FakeWindow:
    """替掉真实的 TrayWindow：只记录调用了什么，不碰 Win32。"""

    available = True

    def __init__(self, get_state, on_command, title="netclip", letter="N"):
        self.get_state = get_state
        self.on_command = on_command
        self.notifications = []
        self.destroyed = 0
        self.created = 0

    def create(self):
        self.created += 1
        return True

    def destroy(self):
        self.destroyed += 1

    def notify(self, title, text, level="info"):
        self.notifications.append((level, text))
        return True


@pytest.fixture()
def controller(monkeypatch):
    from netclip.core import tray as core_tray

    monkeypatch.setattr(core_tray, "TrayWindow", FakeWindow)
    session = FakeSession()
    quit_calls = []
    ctl = core_tray.TrayController(session, quit_callback=lambda: quit_calls.append(1), log_path="")
    ctl.session = session
    ctl._quit_calls = quit_calls  # type: ignore[attr-defined]
    return ctl


def test_toggle_command_flips_state(controller):
    window = controller.window
    initial = controller.session.router.enabled
    window.on_command(Command.TOGGLE)
    assert controller.session.router.toggles == 1
    assert controller.session.router.enabled is not initial
    assert window.notifications, "切换后应该给用户一个提示"


def test_recapture_command(controller):
    controller.window.on_command(Command.RECAPTURE)
    assert controller.session.router.recaptures == 1


def test_quit_command_calls_callback(controller):
    controller.window.on_command(Command.QUIT)
    assert controller._quit_calls == [1]  # type: ignore[attr-defined]


def test_copy_status_puts_text_on_clipboard(controller):
    """把诊断信息一键复制到剪贴板 —— 出问题时让用户能直接把它贴出来。"""
    from netclip.win import clipboard as cb
    from tests.test_win_clipboard import _snapshot_then_restore

    def body():
        controller.window.on_command(Command.COPY_STATUS)
        snap = cb.capture(max_per_format=1024 * 1024)
        item = snap.by_name("CF_UNICODETEXT")
        assert item is not None
        text = item.data.decode("utf-16-le")
        assert "session-status" in text
        assert "clip-status" in text
        assert "files-status" in text
        assert "通道" in text  # 来自 tooltip 的第一行

    _snapshot_then_restore(body)


def test_unknown_command_does_not_raise(controller):
    controller.window.on_command(9999)  # 不该抛异常
    assert controller.session.router.toggles == 0


def test_status_text_contains_all_sections(controller):
    text = controller.status_text()
    assert "session-status" in text
    assert "clip-status" in text
    assert "files-status" in text


def test_state_reflects_session(controller):
    state = controller._build_state()  # noqa: SLF001
    assert state.enabled is True
    assert state.input_up is True
    assert state.clip_up is True
    assert state.file_up is False
    assert state.peer == "desk-b"
    assert "剪贴板 ↑3 ↓1" in state.detail
    assert "文件 ↑2 ↓1" in state.detail


def test_notify_without_tray_falls_back_to_log(monkeypatch):
    """托盘不可用（比如无桌面会话）时，通知必须退化成日志而不是丢消息或抛异常。"""
    from netclip.core import tray as core_tray

    monkeypatch.setattr(core_tray, "TrayWindow", FakeWindow)
    session = FakeSession()
    ctl = core_tray.TrayController(session, quit_callback=lambda: None)
    ctl.window.available = False
    ctl.notify("warn", "测试消息")  # 不应抛异常
    assert ctl.notifications == 1


def test_controller_create_and_destroy(controller):
    assert controller.create() is True
    assert controller.window.created == 1
    controller.destroy()
    assert controller.window.destroyed == 1


# --------------------------------------------------------------------- 图标生成


def test_icon_creation_returns_handle():
    """真的用 GDI 画一个图标。这一步在部分机器上会因 HDC 句柄类型问题失败，
    所以值得保留一个直接断言。"""
    from netclip.win.tray import make_icon_hicon
    from netclip.win import winapi as w

    hicon = make_icon_hicon(COLOR_ACTIVE)
    assert hicon, "应该能画出一个图标句柄"
    w.user32.DestroyIcon(hicon)


def test_notify_icon_data_struct_size():
    """`NOTIFYICONDATAW` 是变长结构，cbSize 算错会被系统读越界（经典崩溃点）。"""
    import ctypes

    from netclip.win import winapi as w

    assert ctypes.sizeof(w.NOTIFYICONDATAW) == 976
