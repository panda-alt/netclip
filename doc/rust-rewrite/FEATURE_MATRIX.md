# 功能映射

| Python 功能 | Rust 位置 | 状态 |
|---|---|---|
| 配置默认值、校验、旧配置 | core/config | 已实现迁移、保留注释和未知字段、原子保存与冲突检测 |
| 屏幕坐标、共享边 | core/geometry | 已实现方向对齐和物理交集限制，含不同尺寸测试 |
| 输入路由、合并、释放 | core/input、app | 已实现返回边缘、移动合并和断线释放 |
| 三通道和握手 | core/protocol、auth、runtime | 已实现认证、通道检查、心跳、重连和代次 |
| 键鼠钩子、注入、热键 | input | Windows 适配已实现，权限级别与真实设备待验收 |
| 剪贴板文本、RTF、HTML、图像 | transfer | 已实现格式读写、策略、回声抑制和 HTML 图片处理 |
| Office、WPS、MathType 私有格式、进程排除、优先级、OLE | transfer | 已实现格式筛选和可选 OLE 转换，真实可编辑粘贴待验收 |
| 文件清单、分块、摘要、阈值询问、暂存、清理 | transfer、app | 已实现双端确认、取消、路径校验和摘要验证 |
| 托盘、通知、设置、暂停 | app、gpui-spike | 已接入后台和 GPUI，真实托盘交互待验收 |
| 自检、网络诊断、剪贴板探测、安装卸载与便携打包 | app、scripts | 已实现命令行及发布脚本 |
| 日志轮换、输入诊断、重连 | app、runtime | 已接入运行时，长期负载待实测 |

具体测试见 TEST_REPORT.md，实机限制见 PORTABLE.md 和 QA_REPORT.md。
