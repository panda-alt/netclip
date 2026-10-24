"""权限级别 / 启动器一致性测试。

背景（真机上遇到的问题）：鼠标移到**任务管理器**这类提权窗口上就"卡住"。
根因不是鼠标算法，是 Windows 的 UIPI —— 未提权进程的低级钩子和 `SendInput`
对已提权窗口一律无效，钩子被系统屏蔽后 netclip 连事件都收不到。这是系统限制
（Deskflow #8611、QQ 远程桌面同样如此），唯一解法是让 netclip 自己提权。

所以这里测三件事：
  1. `is_elevated()` 真的能读到权限级别（参数声明写错会**静默永远返回 False**，
     那样日志会一直骗人，必须专门盯住）；
  2. 自检的每个子命令都绑定了处理函数（`clip-loop` 就漏过一次）；
  3. 启动器菜单里列的自检名和真实子命令集合一致，防止两边各自漂移。
"""

from __future__ import annotations

import ctypes
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import pytest

from netclip import selftest
from netclip.win import winapi as w

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="需要 Windows 令牌 API")

#: 仓库根目录（tests/ 的上一级）
ROOT = Path(__file__).resolve().parent.parent


# ------------------------------------------------------------------ 权限读取


def test_token_query_actually_succeeds():
    """`is_elevated()` 不能是因为 API 调用失败才返回 False。

    这是最阴的失败模式：`GetTokenInformation` 的参数一旦声明错（比如 HANDLE 用
    c_void_p 以外的类型），调用**不会抛异常**，只会返回 False。于是"普通用户"和
    "读不出来"在日志里长得一模一样，排查时会被带偏。这里直接照着 `is_elevated()`
    的写法调一遍原始 API，确认它真的成功了。
    """
    token = w.wintypes.HANDLE()
    opened = w.kernel32.OpenProcessToken(w.kernel32.GetCurrentProcess(), w.TOKEN_QUERY, ctypes.byref(token))
    assert opened, "OpenProcessToken 失败，ctypes 声明有问题"
    try:
        info = w.wintypes.DWORD()
        returned = w.wintypes.DWORD()
        ok = w.advapi32.GetTokenInformation(
            token,
            w.TOKEN_ELEVATION,
            ctypes.byref(info),
            ctypes.sizeof(info),
            ctypes.byref(returned),
        )
        assert ok, "GetTokenInformation 失败 —— is_elevated() 会永远返回 False"
        assert returned.value == ctypes.sizeof(info) == 4
        assert bool(info.value) == w.is_elevated()
    finally:
        w.kernel32.CloseHandle(token)


def test_is_elevated_is_a_stable_bool():
    first = w.is_elevated()
    assert isinstance(first, bool)
    # 权限级别在一次进程生命周期内不可能变，重复调用必须一致
    assert w.is_elevated() == first


def test_token_elevation_info_class_is_a_plain_dword():
    """`TokenElevation` 返回的是一个 DWORD，不是结构体。

    写错成结构体时 `GetTokenInformation` 会因为缓冲区大小不符而失败 —— 又一个
    静默返回 False 的途径。
    """
    assert w.TOKEN_ELEVATION == 20
    assert ctypes.sizeof(w.wintypes.DWORD) == 4


def test_uiaccess_and_desktop_queries_are_sane():
    """`UIAccess` / 输入桌面 / UAC 安全桌面 三个查询必须返回"像样"的值。

    这三个绑定都很容易写错（信息类编号、缓冲区大小、`argtypes`），而写错的后果
    是**静默**的：要么恒 False、要么返回空串，日志里那行提示就变成了假信息。
    所以至少要钉住"形状"：类型对、拿得到名字、名字不是乱码。
    """
    assert w.TOKEN_UIACCESS == 26
    assert isinstance(w.has_uiaccess(), bool)

    desktop = w.active_input_desktop_name()
    assert isinstance(desktop, str)
    assert desktop, "在我们自己的会话里应该能读到输入桌面名"
    assert desktop.isprintable(), "读回来的是乱码说明缓冲区/长度参数写错了（%r）" % desktop

    secure = w.uac_prompts_use_secure_desktop()
    assert secure is None or isinstance(secure, bool)


def test_secure_desktop_transition_is_logged(monkeypatch):
    """输入被切到安全桌面时必须**只在翻转时**打日志，且说清"提权也没用"。

    安全桌面激活期间钩子和 `SendInput` 一律失效（提权也一样），现象是"鼠标卡住"，
    而这跟钩子坏了 / 断线 / 几何算错长得一模一样 —— 不在日志里点出来，排查就要从头猜。

    只在翻转时打，是因为看门狗每 0.5 秒跑一轮，每轮都打会把日志刷爆。
    """
    from netclip.core import watchdog as wd

    seen = []

    class FakeLog:
        def warning(self, msg, *a):
            seen.append(("warn", msg % a if a else msg))

        def info(self, msg, *a):
            seen.append(("info", msg % a if a else msg))

    current = {"name": "Default"}
    monkeypatch.setattr(wd, "log", FakeLog())
    monkeypatch.setattr(w, "active_input_desktop_name", lambda: current["name"])

    dog = wd.Watchdog(
        is_peer_input_ready=lambda: True,
        is_remote_mode=lambda: False,
        recapture=lambda reason: None,
        release_all=lambda: None,
        last_recv_age=lambda: 0.0,
        timeout_sec=5.0,
    )

    dog.tick()
    assert not seen, "普通桌面不该打任何东西"

    current["name"] = "Winlogon"  # UAC 提权提示
    dog.tick()
    dog.tick()  # 再跑一轮：不能重复打
    warns = [msg for kind, msg in seen if kind == "warn"]
    assert len(warns) == 1, "安全桌面只该打一条，实际 %d 条" % len(warns)
    assert "安全桌面" in warns[0] and "提权也一样" in warns[0]
    assert dog.stats["secure_desktop_enter"] == 1

    current["name"] = "Default"
    dog.tick()
    assert any("恢复" in msg for kind, msg in seen if kind == "info")


# ------------------------------------------------------------------ 自检命令行


def _subcommands() -> "dict[str, object]":
    parser = selftest.build_parser()
    for action in parser._actions:  # noqa: SLF001 - argparse 没有公开的取子命令方式
        choices = getattr(action, "choices", None)
        if isinstance(choices, dict) and choices:
            return choices
    raise AssertionError("自检解析器里没有子命令")


def test_every_subcommand_has_a_handler():
    """每个子命令都必须 `set_defaults(func=...)`。

    漏掉的那个不会报错，只会打印帮助并以退出码 2 结束 —— 在启动器里看起来
    就像"自检失败"，而真正的原因是这个开关根本没接上。
    """
    missing = [name for name, sub in _subcommands().items() if sub.get_default("func") is None]
    assert not missing, "这些子命令没有绑定处理函数: %s" % ", ".join(sorted(missing))


def _documented_subcommands(path) -> "dict[str, int]":
    """把文档里提到的 `netclip.selftest <子命令>` 抠出来，返回 {名字: 行号}。"""
    text = path.read_text(encoding="utf-8")
    found = {}
    for match in re.finditer(r"netclip\.selftest\s+([a-z][a-z0-9-]*)", text):
        found.setdefault(match.group(1), text[: match.start()].count("\n") + 1)
    return found


def test_docs_only_advertise_real_subcommands():
    """README / config.example.toml 里教人跑的 `selftest xxx` 必须真的存在。

    真踩过：`netclip/debug/` 被删掉之后，README 和配置示例里还在教
    `selftest trace-compare`，照做就是一个 argparse 错误 —— 而文档是用户唯一
    会去看的地方，它撒谎比代码有 bug 更浪费时间。
    """
    real = set(_subcommands())
    problems = []
    for name in ("README.md", "doc/readme_advance.md", "config.example.toml"):
        for sub, line in sorted(_documented_subcommands(ROOT / name).items(), key=lambda kv: kv[1]):
            if sub not in real:
                problems.append("%s:%d 提到了不存在的子命令 %r" % (name, line, sub))
    assert not problems, "文档里的自检命令对不上: \n  " + "\n  ".join(problems)


def test_docs_do_not_mention_the_removed_debug_modules():
    """文档里不该再出现已经删掉的 `netclip.debug.*` 功能。

    鼠标追踪 CSV、每秒输入诊断、整条链路日志这三块依赖 `netclip/debug/`，
    那个包已经删了。留着的文档会让人以为打开某个开关就能用。
    """
    banned = ("netclip.debug.", "debug.chain_lines", "debug.mouse", "trace-compare", "mouse-trace")
    problems = []
    for name in ("README.md", "doc/readme_advance.md", "config.example.toml"):
        text = (ROOT / name).read_text(encoding="utf-8")
        for needle in banned:
            if needle in text:
                line = text[: text.index(needle)].count("\n") + 1
                problems.append("%s:%d 还在讲 %r" % (name, line, needle))
    assert not problems, "文档里还有已删功能的描述: \n  " + "\n  ".join(problems)


# ------------------------------------------------------------------ 启动器可执行性


def test_shipped_powershell_scripts_parse_cleanly():
    """仓库里自带的每个 .ps1 都必须能被 PowerShell 官方解析器**无错**解析。

    这些脚本用户要**右键运行**，语法坏了就是当场白屏、没有任何提示。
    用官方 Parser 而不是自己数括号：字符串没闭合、管道用错位置这类问题，
    它能直接把行号报出来。
    """
    scripts = sorted(ROOT.glob("*.ps1"))
    assert scripts, "仓库里找不到任何 .ps1"
    for path in scripts:
        script = (
            "$errs = $null; $tokens = $null\n"
            "$ast = [System.Management.Automation.Language.Parser]::ParseFile("
            "'" + str(path).replace("'", "''") + "', [ref]$tokens, [ref]$errs)\n"
            "if ($errs.Count) { $errs | ForEach-Object { Write-Output $_.Message }; exit 2 }\n"
            "exit 0"
        )
        proc = subprocess.run(
            ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script],
            capture_output=True,
            encoding="utf-8",
            errors="replace",
            timeout=120,
        )
        assert proc.returncode == 0, "%s 解析失败:\n%s\n%s" % (path.name, proc.stdout, proc.stderr)


def test_cmd_launchers_are_ascii_only():
    """`.bat` 必须**纯 ASCII**，而且不能带 BOM。

    `cmd.exe` 按**系统 ANSI 代码页**（中文机器上是 GBK）逐字节读 `.bat`，
    乱码字节里可能含有被当成**命令分隔符**的字符，于是注释的碎片会被当命令执行。
    所以 `.bat` 里的中文一律挪到 `.ps1`（它带 UTF-8 BOM，PowerShell 认得）。
    """
    problems = []
    for path in sorted(ROOT.glob("*.bat")):
        raw = path.read_bytes()
        if raw.startswith(b"\xef\xbb\xbf"):
            problems.append("%s 带了 UTF-8 BOM" % path.name)
        non_ascii = sum(1 for byte in raw if byte > 0x7F)
        if non_ascii:
            problems.append("%s 有 %d 个非 ASCII 字节" % (path.name, non_ascii))
    assert not problems, "; ".join(problems)


def test_hidden_flag_is_listed_and_hides_early():
    """`--hidden` 必须能被 argparse 认出来，且**在重导入之前**就藏好控制台。

    隐藏必须发生在模块导入期：控制台窗口是系统在 `main()` 之前建好的，等到
    `parse_args()` 之后再 `ShowWindow(SW_HIDE)`，用户看到黑窗口闪的时间会明显变长。
    这里用静态检查盯住"顺序"，因为顺序错了功能照样能用、只是会闪。
    """
    from netclip.__main__ import build_parser  # noqa: PLC0415 - 延迟导入

    parser = build_parser()
    stored = {opt for action in parser._actions for opt in action.option_strings}  # noqa: SLF001
    assert "--hidden" in stored, "--hidden 没进 argparse（--help 里看不到）"

    src = (ROOT / "netclip" / "__main__.py").read_text(encoding="utf-8")
    call_at = src.index("_HIDDEN_NOTE = ")
    heavy_at = src.index("from .config import Config")
    assert call_at < heavy_at, "隐藏控制台被放到了重量级导入之后，会多闪一下"


def test_cleanup_script_removes_a_staging_tree():
    """`clean.ps1` 真的能清掉一棵暂存树。

    用 `-Path` 指到临时目录上跑，**不去动真实的暂存区** —— 这也是那个参数存在的
    唯一理由：让这个流程可测。真实的暂存清理由 netclip 自己按 TTL 做，
    这个脚本只是"想现在就清一下"的入口。
    """
    base = Path(tempfile.mkdtemp(prefix="netclip_clean_"))
    staging = base / "staging"
    (staging / "desktop-master" / "aaa").mkdir(parents=True)
    (staging / "desktop-master" / "aaa" / "a.csv").write_bytes(b"x" * 4096)
    assert staging.is_dir()

    proc = subprocess.run(
        [
            "powershell.exe",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            str(ROOT / "clean.ps1"),
            "-Path",
            str(staging),
            "-Yes",
        ],
        capture_output=True,
        encoding="utf-8",  # 同上：脚本输出是 UTF-8，别按 GBK 解
        errors="replace",
        timeout=180,
    )
    assert proc.returncode == 0, proc.stdout + proc.stderr
    assert not staging.exists(), "暂存目录没被清掉"


# ------------------------------------------------------------------ 脚本编码


def test_powershell_scripts_carry_a_utf8_bom():
    """每个 .ps1 都必须带 UTF-8 BOM。

    这不是洁癖，是**真踩过的坑**：Windows PowerShell 5.1（也就是 `powershell.exe`）
    在没有 BOM 时不按 UTF-8 读 .ps1，而按系统 ANSI 代码页（中文机器上是 GBK）。
    脚本里的中文全变乱码，某些乱码字节还会构成语法错误，报错行号指向毫不相干的位置
    —— 一个只改了菜单文字的操作，会表现成"第 150 行有个多余的 }"。

    任何文本编辑工具都可能顺手丢掉 BOM，所以用测试钉死。修复方式：
    `python tools/fix_ps1_encoding.py`
    """
    scripts = sorted(ROOT.glob("*.ps1")) + sorted(ROOT.glob("tools/*.ps1"))
    assert scripts, "没有找到任何 .ps1 脚本"
    bad = [str(p.relative_to(ROOT)) for p in scripts if not p.read_bytes().startswith(b"\xef\xbb\xbf")]
    assert not bad, "这些 .ps1 缺 UTF-8 BOM（跑 python tools/fix_ps1_encoding.py）: %s" % ", ".join(bad)
