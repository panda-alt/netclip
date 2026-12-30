# 剪贴板和文件传输

## 接入

`Transfer::new(ClipboardConfig)` 创建工作线程。运行时通过 `reset(generation)` 启用新连接，代次 0 停用。调用 `poll_local()` 获取待发送帧和事件，将网络帧交给 `receive(generation, frame)`。两个调用均返回 `Output`。运行时按 `Message::channel()` 发送帧。命令队列满会返回 WouldBlock，调用方应终止该代次并重置，避免遗漏分块。

`DecisionRequired` 表示文件超过阈值，须由用户选择后调用 `decide(id, allow)`。可通过 `pending_decisions()` 查询仍待决定的项目，使用 `cancel(id)` 取消。进度、交付、取消和错误通过事件返回。接收和发送双方都执行阈值策略。重置清理未完成的暂存和旧代次状态。

## 格式和隐私

Windows 原生接口读取 Unicode、ANSI、HTML、RTF、DIB、EMF 和注册格式。位图可转换为 DIB，WMF 以元数据和字节序列传输，EMF 通过 GDI 转换。注册格式按名称识别，包含 MathType、Equation 和 Office 格式。只有能够读取为全局内存的数据才会原样传输。OLE 的活进程对象、COM 接口、延迟呈现和进程内句柄无法仅靠复制字节重建，因此可编辑性依赖应用。可选 OLE 接管默认关闭，启用后尝试通过 OleGetClipboard、OleSetClipboard 和 OleFlushClipboard 转换。

类别开关、正则排除、来源进程规则、私有格式白名单和粘贴优先顺序均参与筛选。已知密码管理器进程和 Windows 私密剪贴板标记会阻止采集。来源进程无法识别时无法识别所有敏感内容。文件路径、Shell 拖放簿记和虚拟文件格式不会原样写入远端。写入后按剪贴板序号抑制回声。HTML 本地图片仅内联小于 8 MiB 的本地盘图片，并重算 CF_HTML 偏移。

## 文件安全和清理

目录递归保留相对层级和空目录。拒绝路径穿越、盘符、UNC、ADS、保留文件名、重解析点和重复路径。接收写入独立暂存目录，核对偏移、长度和 SHA-256 后原子重命名交付。复用已有文件前重新计算摘要。接收目录的现有祖先会检查重解析属性。防御恶意本机进程在检查与打开之间替换目录仍需基于句柄的进一步加固。

文件夹交付默认位于 Downloads/netclip，剪贴板交付使用本地暂存目录并重建 CF_HDROP。暂存目录由 `cleanup_staging(root, ttl)` 按标记和期限清理。有效传输持有排他标记句柄以避免清理。完整文件内容不经过剪贴板协议。

## 验证范围

纯测试覆盖策略、格式顺序、压缩限制、分块偏移、目录和空文件、路径拒绝、摘要复用、HTML 偏移及 CF_HDROP 编解码。测试未读取或写入用户当前剪贴板。Office、MathType、WPS 的真实粘贴效果、系统私密标记、锁竞争和各类 GDI 句柄仍需授权的交互测试。
