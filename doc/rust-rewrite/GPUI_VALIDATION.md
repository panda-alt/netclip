# GPUI 验证

## 依赖与构建

独立工程位于 rust/gpui-spike，包名 netclip-settings。锁定 gpui-pre 和 gpui-pre-platform 0.3.14，对应 Zed f126950 快照，Apache-2.0。Arke 使用同版本系列，Argus 使用自行维护的 GPUI/D3D11 代码。两者均为 AGPL 项目，本工程未复制其代码或素材。

在项目根目录运行：

```powershell
cargo build --locked --manifest-path rust/gpui-spike/Cargo.toml
cargo build --release --locked --manifest-path rust/gpui-spike/Cargo.toml
```

开发版位于 rust/gpui-spike/target/debug/netclip-settings.exe。发布版位于对应 release 目录。首次本机 MSVC 开发构建耗时 6 分 48 秒，后续增量约 10 至 23 秒。需要 Windows MSVC 构建工具与 Windows SDK。Windows 10/11 目标中的最低版本尚未通过独立系统验证。

## 使用

设置进程通过当前用户命名管道连接后台。关闭窗口退出设置进程。启动参数 --preview 启用无副作用示例，--offline 禁止连接后台，--config PATH 指定配置位置。离线保存会校验配置并检查文件冲突，后台在线时由 IPC 保存。

## 验证范围

本机已显示中文和处理 Unicode 文本输入。真实 IME 组合及候选窗尚未验证。程序内比例 100%、150%、200% 已在本机检查。该测试不能代替操作系统 DPI 验证。侧栏使用较小的缩放上限以保持导航可访问。已实现浅深色卡片、原生标题栏深色能力探测和屏幕布局方向示意。

截图及测试限制见 QA_REPORT.md。Windows 10 和多显示器 DPI、真实双端传输及资源长期观察尚需单独验证。

参考 [Arke](https://github.com/Koimsurai/Arke) 和 [Argus](https://github.com/Ray-lea/Argus)。

