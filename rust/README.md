# Netclip Rust 版

Windows 10/11 便携应用，包含后台 netclip.exe 和按需启动的 GPUI 设置程序 netclip-settings.exe。

## 构建

需要 Windows MSVC Rust 工具链。使用 PowerShell 在仓库根目录运行：

    cargo test --manifest-path rust/Cargo.toml --workspace --locked
    cargo build --manifest-path rust/Cargo.toml --release --locked -p netclip-app
    cargo build --manifest-path rust/gpui-spike/Cargo.toml --release --locked
    .\rust\scripts\package-portable.ps1
    .\rust\scripts\archive-portable.ps1

脚本默认输出到 dist-rust/netclip。已有输出时需显式传入 -Force，旧目录会移到备份位置。发布包不包含真实配置、日志或用户素材。

归档脚本默认写入 dist-rust/netclip.zip。已有归档时请指定新的 ArchivePath，脚本不会覆盖现有文件。

## 使用

将发布包解压到可写目录，启动 netclip-settings.exe。在「运行状态」点击「启动后台」，首次启动会生成配置和随机配对密钥。连接两台设备时，在「设备与网络」和「屏幕布局」填写对端地址和屏幕方向，并使用相同的配对密钥。后台运行后可在「通用设置」启用登录时以最高权限启动。关闭设置窗口不会停止后台。详细配置、自启和权限说明见 [便携使用说明](../doc/rust-rewrite/PORTABLE.md)。

## 工程

- crates/netclip-core 包含配置、协议、输入状态和 IPC 数据类型。
- crates/netclip-input 提供 Windows 键鼠钩子与注入。
- crates/netclip-transfer 处理剪贴板、文件、暂存和隐私策略。
- crates/netclip-runtime 提供网络会话与当前用户命名管道。
- crates/netclip-app 提供后台入口、托盘和命令行。
- gpui-spike 是独立 Cargo 工作区，构建设置程序。

[功能映射](../doc/rust-rewrite/FEATURE_MATRIX.md) · [架构](../doc/rust-rewrite/ARCHITECTURE.md) · [测试报告](../doc/rust-rewrite/TEST_REPORT.md) · [便携使用说明](../doc/rust-rewrite/PORTABLE.md)

## 高级命令

netclip.exe 是后台程序。netclip.exe --check 检查配置，--diagnostics 输出基础配置诊断，--selftest 执行离线协议自检。使用 --config 路径可指定配置文件。--install 和 --uninstall 可管理当前用户的最高权限登录任务。

--clip-probe 仅列出当前剪贴板的格式名称和大小，执行时会读取剪贴板。--cleanup-staging 清理已过期且带 Netclip 标记的剪贴板交付暂存目录。--no-hooks 需要显式 --config 路径，仅用于隔离验证。该模式禁用键鼠钩子、剪贴板和对端拨号，使用随机临时密钥并仅绑定回环地址。

项目采用 GPL-3.0-or-later，见仓库 [LICENSE](../LICENSE)。第三方许可见 [许可与版权声明](../doc/rust-rewrite/THIRD_PARTY_NOTICES.md)，筛选方法见 [许可审计](../doc/rust-rewrite/LICENSE_AUDIT.md)。


