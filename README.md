# netclip

通过局域网共享两台 Windows 电脑的键鼠，同步剪贴板和文件。当前版本使用 Rust 构建，支持 Windows 10/11 x64。

## 与同类软件对比

| | netclip | [Deskflow](https://github.com/deskflow/deskflow)（Synergy 开源延续版） | [Mouse without Borders](https://learn.microsoft.com/zh-cn/windows/powertoys/mouse-without-borders)（PowerToys） |
|---|---|---|---|
| 剪贴板文字同步 | 🟢 | 🟢 | 🟢 |
| 保留Word 格式 | 🟢 | 🔴 仅纯文本 | 🔴 仅纯文本 |
| MathType 公式 | 🟢 可编辑公式 | 🔴 | 🔴 |
| PPT 形状 | 🟡 形状退化为图片，形状内文字可正常粘贴 | 🔴 | 🔴 |
| 多文件复制粘贴 | 🟢 任意数量，大小上限可配置 | 🟡 仅实验性单文件拖放 | 🟡 仅单文件且有 100MB 上限 |
| 稳定性 | 🟢 断线自动重连 | 🟡 输入稳定；图片和大剪贴板有较多失效反馈（[#7255](https://github.com/deskflow/deskflow/issues/7255)、[讨论 #9395](https://github.com/deskflow/deskflow/discussions/9395)） | 🟡 有剪贴板用一段时间后失效、需重启服务的用户反馈（[PowerToys #30259](https://github.com/microsoft/PowerToys/issues/30259)） |
| 典型内存占用 | 🟢 ~1.5 MiB（后台） | 🟢 数十 MB（单进程） | 🟡 多进程合计常超 100 MB，偶发内存泄漏反馈（[PowerToys #43581](https://github.com/microsoft/PowerToys/issues/43581)） |
| 跨平台兼容性 | 🟡 仅 Windows | 🟢 Windows / macOS / Linux（Wayland 支持有限） | 🟡 仅 Windows |
| UAC 界面兼容性 | 🟡 需提权并关闭安全桌面 | 🟡 需提权并关闭安全桌面（[#8611](https://github.com/deskflow/deskflow/issues/8611)） | 🟢 可操作 UAC 弹窗（以系统服务运行） |

🟢 支持 ｜ 🟡 部分支持 / 需配置 ｜ 🔴 不支持

Netclip 为本机已连接后台的专用工作集实测（任务管理器进程页口径），设置窗口关闭。

## 功能

- 将光标移到屏幕边缘即可切换到另一台电脑，键盘输入随光标切换。
- 同步文本、富文本、HTML 和图片，并提供 Office、WPS、MathType 等格式的处理选项。可编辑粘贴效果取决于接收端应用和格式。
- 支持多文件复制和粘贴，可设置传输阈值。传输时会校验文件摘要。
- 连接中断后自动重连。托盘菜单可暂停共享、打开设置或退出后台。

键鼠、剪贴板和文件在局域网中以明文传输，请仅在可信网络使用。

## 使用方法

1. 将便携版的整个文件夹解压到两台电脑上当前用户可写的位置，例如 `D:\netclip`。双击 `netclip-settings.exe` 打开设置。
2. 在「运行状态」点击「启动后台」。首次启动会在程序目录生成 `config.toml` 和随机配对密钥。
3. 在「设备与网络」填写各自的设备名和对方的地址，在「屏幕布局」选择对方所在方向。两台电脑的方向应相反，配对密钥应相同。保存并应用，确保配置中的三个 TCP 端口可访问。
4. 需要登录后自动启动时，先启动后台，再到「通用设置」开启「登录时以最高权限启动」，按 Windows 提示用当前管理员账户授权。关闭开关即可停用自启。

关闭设置窗口后，后台会继续运行。要停止共享，请在系统托盘的 Netclip 菜单中选择退出。需要操作管理员窗口时，可从托盘选择以管理员身份重启并确认 UAC。

移动便携目录后，请重新启用自启以更新任务路径。若使用过旧 Python 版，请先关闭旧版自启并检查任务计划程序中是否仍有旧任务。

完整配置、日志位置和启动故障处理见 [便携使用说明](doc/rust-rewrite/PORTABLE.md)。

## 开发与构建

从源码制作便携包时，构建命令见 [Rust 工程说明](rust/README.md)。功能覆盖情况见 [功能映射](doc/rust-rewrite/FEATURE_MATRIX.md)，测试范围见 [测试报告](doc/rust-rewrite/TEST_REPORT.md)。

## 开源协议

Copyright (C) 2026 netclip

This program is free software: you can redistribute it and/or modify
it under the terms of the GNU General Public License as published by
the Free Software Foundation, either version 3 of the License, or
(at your option) any later version.

This program is distributed in the hope that it will be useful,
but WITHOUT ANY WARRANTY; without even the implied warranty of
MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
GNU General Public License for more details.

You should have received a copy of the GNU General Public License
along with this program.  If not, see <https://www.gnu.org/licenses/>.
