# netclip

通过网络使两台 Windows 电脑鼠标共享，剪贴板同步。

## 与同类软件对比

| | netclip | [Deskflow](https://github.com/deskflow/deskflow)（Synergy 开源延续版） | [Mouse without Borders](https://learn.microsoft.com/zh-cn/windows/powertoys/mouse-without-borders)（PowerToys） |
|---|---|---|---|
| 剪贴板文字同步 | 🟢 | 🟢 | 🟢 |
| 保留Word 格式 | 🟢 | 🔴 仅纯文本 | 🔴 仅纯文本 |
| MathType 公式 | 🟢 可编辑公式 | 🔴 | 🔴 |
| PPT 形状 | 🟡 形状退化为图片，形状内文字可正常粘贴 | 🔴 | 🔴 |
| 多文件复制粘贴 | 🟢 任意数量，大小上限可配置 | 🟡 仅实验性单文件拖放 | 🟡 仅单文件且有 100MB 上限 |
| 稳定性 | 🟢 断线自动重连 | 🟡 输入稳定；图片和大剪贴板有较多失效反馈（[#7255](https://github.com/deskflow/deskflow/issues/7255)、[讨论 #9395](https://github.com/deskflow/deskflow/discussions/9395)） | 🟡 有剪贴板用一段时间后失效、需重启服务的用户反馈（[PowerToys #30259](https://github.com/microsoft/PowerToys/issues/30259)） |
| 典型内存占用 | 🟢 ~14 MB（本机实测，空闲常驻） | 🟢 数十 MB（单进程） | 🟡 多进程合计常超 100 MB，偶发内存泄漏反馈（[PowerToys #43581](https://github.com/microsoft/PowerToys/issues/43581)） |
| 跨平台兼容性 | 🟡 仅 Windows | 🟢 Windows / macOS / Linux（Wayland 支持有限） | 🟡 仅 Windows |
| UAC 界面兼容性 | 🟡 需提权并关闭安全桌面 | 🟡 需提权并关闭安全桌面（[#8611](https://github.com/deskflow/deskflow/issues/8611)） | 🟢 可操作 UAC 弹窗（以系统服务运行） |

🟢 支持 ｜ 🟡 部分支持 / 需配置 ｜ 🔴 不支持


## 使用方法

1. 把 `dist\netclip\` **整个文件夹**复制到两台电脑的任意位置（例如 `D:\netclip`）。

2. 下载Git项目目录的`config.example.toml`并重命名为 `config.toml` ，放到本地exe同目录，修改其中三个配置：

   | 配置项 | 填写内容 |
   |---|---|
   | `network.peer_ip` | **对方**的 IP 地址或计算机名称 |
   | `layout.peer_position` | 对方在这块屏幕的哪一侧：`right` / `left` / `up` / `down`（两边必须相反） |
   | `security.psk` | 两台填**同一个**随机字符串（防止连到别人的 netclip） |

3. 设置开机自启：以管理员权限运行同目录的 **`install.ps1`**，把 netclip 注册成计划任务。
   运行同目录的 **`uninstall.ps1`** 可一键移除。

   也可手动添加「任务计划程序」，需选择「只在用户登录时运行」、「使用最高权限运行」、
   登录时触发，并添加 `--hidden` 参数屏蔽黑色窗口。

> 快捷键；`Ctrl+Alt+Home` 把光标拉回本机，
> `Ctrl+Alt+Pause` 暂停 / 恢复共享。完整配置与排障手册见
> [doc/readme_advance.md](doc/readme_advance.md)。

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
