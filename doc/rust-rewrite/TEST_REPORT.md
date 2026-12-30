# 测试记录

Windows 上运行 `cargo test --manifest-path rust/Cargo.toml --workspace --locked --offline`，39 项通过。core 14 项涵盖配置、认证、帧边界、屏幕交集与输入路由。input 5 项涵盖热键和注入坐标转换。runtime 2 项涵盖当前用户管道配置冲突，以及回环双端三通道和重连。transfer 18 项涵盖格式策略、压缩限制、HTML、路径、目录、严格分块、双端确认和取消。

网络测试使用回环临时端口及独立测试密钥。测试配置使用临时目录，未启动真实键鼠钩子或操作用户剪贴板。

上述测试未验证 Office 和 MathType 的真实可编辑粘贴、不同 Windows 权限级别间注入、双机网络及实际托盘交互。需要在相应 Windows 环境执行实机验收。

## 发布验证

`rust/scripts/package-portable.ps1` 已在 Windows x64 MSVC 上完成静态 CRT release 构建。PE 导入表审计确认两个程序均无动态 VC 运行库导入或延迟导入。后台导入 Windows 系统 DLL，设置窗口还使用系统图形、文本及辅助功能 DLL。

后台 `--selftest` 返回 0，`--check --config config.example.toml` 输出配置有效。由于本机存在用户正在运行的 Netclip 实例，没有启动第二个 `--no-hooks` 后台，以免碰到现有实例的命名管道。未操作真实剪贴板或钩子。

发布目录包含两个 EXE、示例配置、项目许可、第三方许可和说明。未包含真实配置、日志或用户文件。使用 `rust/scripts/archive-portable.ps1` 生成 ZIP。

## 设置程序隔离验收

最终 release 设置程序通过预览模式 Ctrl+3 页面切换和退出，退出码为 0。隔离离线配置中通过 Ctrl+2 切换、编辑、取消退出并保留修改，随后选择丢弃并退出，退出码为 0。配置文件的 SHA256 在测试前后保持不变。此项验证未使用真实网络连接或用户配置。
