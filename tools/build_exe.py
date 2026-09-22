"""用 PyInstaller 把 netclip 打包成 exe。

用法::

    python tools/build_exe.py            # 默认: dist/netclip/ 目录版（推荐）
    python tools/build_exe.py --onefile  # 单文件版（见下方取舍）

**目标机器不需要装 Python** —— PyInstaller 会把整个 CPython 运行时
（`python310.dll`、标准库、`VCRUNTIME140.dll`）一起打进去。
验证方式：把 PATH 砍到只剩 `C:\\Windows\\System32`（`Get-Command python` 找不到），
exe 照跑，`--selftest env` 还会报出内置的那个 Python 版本。

为什么默认是**目录版**而不是单文件
----------------------------------

`--onefile` 每次启动都要把自己解压到 `%TEMP%\\_MEIxxxxxx`（约 11.8 MB）。
正常退出会清掉，但**被强杀不会** —— 而 netclip 恰恰经常被强杀
（`start.bat` 的第 3/4 项就是 `Stop-Process -Force`），一次一个 11.8 MB
的垃圾目录，悄无声息地堆着（真机上实测堆了 6 个，70.9 MB）。

另外它启动还要慢 1~2 秒，而且**正在运行的那个实例依赖它的 `_MEI` 目录** ——
清理临时文件时很容易误删到它（真机上就误删过一次）。

目录版（`--onedir`）没有这些问题：27 个文件、13.8 MB，拖一次就行，
不产生任何临时垃圾。相比之下源码树是几百个文件，还是少得多。

其余的选项
----------

**保留控制台（不加 `--noconsole`）** —— `--check` / `--dump-formats` / 全部自检
都要输出，砍掉控制台这些就全瞎了。"不弹窗"是**启动方式**的事：计划任务里勾
"只在用户登录时运行"不会弹窗，脚本启动用 `Start-Process -WindowStyle Hidden`。

**`config.example.toml` 打进包，`config.toml` 绝不打进包** —— 前者是程序自带的
只读资源（`config.resource_path()`），后者每台机器不一样、用户要手改，
必须在 exe 旁边（`config.app_dir()`）。

**`--noupx`** —— UPX 压过的 exe 更容易被杀毒软件误报，而 netclip 常驻运行，
被拦一次很难查。省那点体积不值得。
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILD_DIR = ROOT / "build"
DIST_DIR = ROOT / "dist"
ENTRY = BUILD_DIR / "netclip_entry.py"

#: PyInstaller 的入口脚本，构建时生成。
#:
#: 不能让 PyInstaller 直接把 `netclip/__main__.py` 当入口：那个文件用的是包内
#: 相对导入（`from . import __init__` 之类），当脚本跑会 ImportError。
ENTRY_CODE = '''"""PyInstaller 的入口脚本 —— 由 tools/build_exe.py 生成，不进版本库。

`netclip/__main__.py` 用的是包内相对导入，不能直接当脚本喂给 PyInstaller，
所以这里包一层。
"""

import sys

from netclip.__main__ import main

if __name__ == "__main__":
    sys.exit(main())
'''


def pyinstaller_command(onefile: bool) -> "list[str]":
    """拼出完整的 PyInstaller 命令行。

    单独抽成函数是为了能被测试**直接断言** —— 这里少一个选项都会出问题
    （见模块文档），不该只靠读代码来确认。见 `tests/test_packaging.py`。
    """
    return [
        sys.executable,
        "-m",
        "PyInstaller",
        "--noconfirm",
        "--clean",
        #: UPX 压过的 exe 更容易被杀毒软件误报，得不偿失。
        "--noupx",
        "--onefile" if onefile else "--onedir",
        "--name",
        "netclip",
        #: `config.example.toml` 放进包根（"源<分隔符>目标"，Windows 上是 `;`）
        "--add-data",
        "%s%s." % (ROOT / "config.example.toml", os.pathsep),
        "--paths",
        str(ROOT),
        "--distpath",
        str(DIST_DIR),
        "--workpath",
        str(BUILD_DIR / "pyinstaller"),
        "--specpath",
        str(BUILD_DIR),
        str(ENTRY),
    ]


def artifact_path(onefile: bool) -> Path:
    """这次构建会产出哪个东西。"""
    return DIST_DIR / ("netclip.exe" if onefile else "netclip")


def main(argv: "list[str] | None" = None) -> int:
    parser = argparse.ArgumentParser(description="把 netclip 打包成 exe")
    parser.add_argument(
        "--onefile",
        action="store_true",
        help="打成单个 exe（代价：每次启动自解压到 %%TEMP%%，强杀会残留约 11.8 MB）",
    )
    parser.add_argument("--keep-build", action="store_true", help="保留 build/ 中间产物")
    args = parser.parse_args(argv)

    try:
        import PyInstaller  # noqa: F401
    except ImportError:
        print("没有 PyInstaller。先装：python -m pip install pyinstaller", file=sys.stderr)
        return 1

    if not (ROOT / "config.example.toml").is_file():
        print("找不到 config.example.toml，无法打进包里。", file=sys.stderr)
        return 1

    BUILD_DIR.mkdir(parents=True, exist_ok=True)
    ENTRY.write_text(ENTRY_CODE, encoding="utf-8")

    #: 先删掉旧产物。留着的话构建失败时用户会拿到一个**旧的**产物却以为成功了。
    target = artifact_path(args.onefile)
    if target.is_dir():
        shutil.rmtree(target, ignore_errors=True)
    elif target.exists():
        target.unlink()

    cmd = pyinstaller_command(args.onefile)
    print("=== 打包（%s）===" % ("单文件" if args.onefile else "目录版"))
    print("  " + " ".join(cmd[2:]))
    result = subprocess.run(cmd, cwd=str(ROOT))
    if result.returncode != 0:
        print("\n打包失败（PyInstaller 退出码 %d）" % result.returncode, file=sys.stderr)
        return result.returncode

    if not args.keep_build:
        shutil.rmtree(BUILD_DIR / "pyinstaller", ignore_errors=True)

    print("\n=== 产物 ===")
    if args.onefile:
        print("  %s  （%.1f MB，单文件）" % (target, target.stat().st_size / 1024 / 1024))
    else:
        files = [f for f in target.rglob("*") if f.is_file()]
        total = sum(f.stat().st_size for f in files)
        print("  %s\\  （%d 个文件，共 %.1f MB）" % (target, len(files), total / 1024 / 1024))

    #: 另一次构建的产物留在同一个 dist 里很容易被误运行。
    stale = artifact_path(not args.onefile)
    if stale.exists():
        print("")
        print("  注意: %s 是**另一次**构建的旧产物，这次没有更新它。" % stale)
        print("        确认不用了就删掉；如果它正在运行，先停掉再删。")

    exe = target / "netclip.exe" if not args.onefile else target
    print("")
    print("  部署：把上面那个%s复制到另一台机器，然后：" % ("文件" if args.onefile else "文件夹"))
    print("    netclip.exe --gen-config     # 第一次：生成 config.toml（写在 exe 旁边）")
    print("    改 config.toml 里的 peer_ip / peer_position / psk")
    print("    netclip.exe --check          # 校验配置")
    print("    netclip.exe                  # 启动")
    print("")
    print("  自检: netclip.exe --selftest keys --seconds 8")
    print("  完整路径: %s" % exe)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
