# Windows 发布许可审计

运行 python 3.10+ 和 Cargo，在仓库执行 powershell -File rust/scripts/license-list.ps1。
需要已缓存的依赖或可访问 Cargo registry。生成器使用 --locked，不编译程序。

目标为 x86_64-pc-windows-msvc。分别从 netclip-app 和 netclip-settings 使用默认特性运行 cargo tree -e normal 与 -e normal,build。按包身份去重，包含本地包的数量分别为 300 和 315。

发布清单包含 normal 图中的 registry 包及仓库内 Lucide 图标。过程宏可能只在编译期执行，因此该图仍为保守清单。build 专属依赖是编译辅助工具，不自动视为随程序分发。gpui-pre 的 Windows 资源及 gpui-pre-windows 的着色器源属于已列出的相应组件。

仅 build 图新增的包如下。

- autocfg 1.5.2
- cc 1.16.0
- embed-resource 3.0.12
- find-msvc-tools 0.1.18
- libc 0.2.192
- rustc_version 0.4.1
- semver 1.0.28
- serde_spanned 1.1.3
- shlex 2.0.1
- toml 1.2.3+spec-1.1.0
- toml_writer 1.2.0+spec-1.1.0
- version_check 0.9.5
- vswhom 0.1.0
- vswhom-sys 0.1.3
- winreg 0.56.0

缺少包内许可时，使用 third-party-notice-supplements 中对应版本的上游提交许可，来源记录在 sources.json。seahash 使用旧许可档案中的 Debian 上游版权及 MIT 正文。原始许可与 NOTICE 仍按组件保留索引。
