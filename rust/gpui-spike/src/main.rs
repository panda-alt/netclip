#![windows_subsystem = "windows"]
mod input;
mod ipc;
mod form;
mod touch;
mod scrollbar;
mod icons;
mod startup_error;
mod switch;
mod multiline;
mod log_dialog;
use gpui::{App, Bounds, Context, Entity, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size};
use gpui_platform::application;
use netclip_core::ipc::{UiCommand, UiResponse, UiStatus};
use std::sync::mpsc;

const PAGES: [&str; 8] = ["运行状态", "设备与网络", "屏幕布局", "键鼠共享", "剪贴板与文件", "通用设置", "安全", "高级配置"];

fn monitor(name: &'static str, color: u32, scale: f32) -> impl IntoElement {
    div().w(px(105.*scale)).h(px(62.*scale)).rounded_md().bg(rgb(color))
        .text_color(rgb(0xffffff)).flex().items_center().justify_center().child(name)
}

fn title_theme(window: &Window, dark: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        if let RawWindowHandle::Win32(handle) = handle.as_raw() {
            let value: i32 = i32::from(dark);
            unsafe {
                let hwnd = handle.hwnd.get() as _;
                let ptr = (&value as *const i32).cast();
                let size = std::mem::size_of::<i32>() as u32;
                if DwmSetWindowAttribute(hwnd, 20, ptr, size) < 0 {
                    let _ = DwmSetWindowAttribute(hwnd, 19, ptr, size);
                }
            }
        }
    }
}

struct Settings {
    focus: gpui::FocusHandle,
    nav_focus: Vec<gpui::FocusHandle>,
    startup_focus: gpui::FocusHandle,
    startup_pending: bool,
    startup_confirming: bool,
    startup_expected: Option<bool>,
    log_dialog_open: bool,
    preview: bool,
    diagnostic: bool,
    config_path: std::path::PathBuf,
    tx: mpsc::Sender<ipc::Request>,
    status: Option<UiStatus>,
    error: Option<String>,
    revision: Option<String>,
    original: String,
    config: netclip_core::config::Config,
    scrolls: Vec<gpui::ScrollHandle>,
    sidebar_scroll: gpui::ScrollHandle,
    wheel_targets: Vec<Option<f32>>,
    wheel_running: bool,
    scrollbar_drag: Option<(usize, f32)>,
    saved: String,
    close_prompt: bool,
    fields: Vec<form::Field>,
    lines: Vec<Entity<input::Input>>,
    page: usize,
    scale: f32,
    dark: bool,
    loading: bool,
    saving: bool,
    offline: Option<netclip_core::config::ConfigFile>,
    advanced: bool,
    message: String,
}

impl Settings {
    fn scroll_handle(&self, index: usize) -> &gpui::ScrollHandle {
        if index == PAGES.len() { &self.sidebar_scroll } else { &self.scrolls[index] }
    }
    fn wheel(&mut self, index: usize, lines: f32, cx: &mut Context<Self>) {
        let handle = self.scroll_handle(index);
        let current = f32::from(handle.offset().y);
        let max = f32::from(handle.max_offset().y);
        let base = self.wheel_targets[index].unwrap_or(current);
        let target = touch::next_offset(base, max, lines * 20. * self.scale);
        self.wheel_targets[index] = Some(target);
        if self.wheel_running { return; }
        self.wheel_running = true;
        cx.spawn(async move |this, cx| {
            let mut last_frame = std::time::Instant::now();
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let now = std::time::Instant::now();
                let elapsed = now.duration_since(last_frame).as_secs_f32();
                last_frame = now;
                let ease = 1. - (-elapsed / 0.030).exp();
                let result = this.update(cx, |view, cx| {
                    let mut active = false;
                    let mut changed = false;
                    for index in 0..view.wheel_targets.len() {
                        let Some(target) = view.wheel_targets[index] else { continue };
                        let handle = view.scroll_handle(index);
                        let current = f32::from(handle.offset().y);
                        let max = f32::from(handle.max_offset().y);
                        let target = touch::next_offset(target, max, 0.);
                        let next = if (target - current).abs() < 0.5 { target } else { current + (target - current) * ease };
                        changed |= touch::scroll_pixels(handle, next - current);
                        if next == target { view.wheel_targets[index] = None; }
                        else { view.wheel_targets[index] = Some(target); active = true; }
                    }
                    view.wheel_running = active;
                    if changed { cx.notify(); }
                    active
                });
                if !result.unwrap_or(false) { break; }
            }
        }).detach();
    }
    fn send(&self, command: UiCommand) { let _ = self.tx.send(ipc::Request::Command(command)); }
    fn load(&mut self, text: String, revision: String, cx: &mut Context<Self>) {
        match form::fields(&text, cx) {
            Ok(mut fields) => {
                form::resolve_log_field(&mut fields, self.config_path.parent().unwrap_or(std::path::Path::new(".")), cx);
                self.config = toml::from_str(&text).unwrap_or_default();
                self.fields = fields;
                self.saved = text.clone();
                self.original = text;
                self.revision = Some(revision);
                self.lines.clear();
                self.advanced = false;
                self.loading = false;
                self.message = "配置已载入".into();
            }
            Err(e) => { self.loading = false; self.message = e; }
        }
    }
    fn document(&self, cx: &App) -> Result<String, String> {
        if self.advanced {
            Ok(self.lines.iter().map(|l| l.read(cx).value()).collect::<Vec<_>>().join("\n"))
        } else { form::document(&self.original, &self.fields, cx) }
    }
    fn navigate(&mut self, page: usize, cx: &mut Context<Self>) {
        self.wheel_targets.fill(None);
        self.scrollbar_drag = None;
        if page == 7 && !self.advanced && self.revision.is_some() {
            match self.document(cx) {
                Ok(text) => {
                    self.lines = text.split('\n').map(|line| cx.new(|cx| {
                        let mut input = input::Input::with_value(line.to_owned(), cx);
                        if line.trim_start().starts_with("psk") && line.contains('=') { input.set_secret(true); }
                        input
                    })).collect();
                    self.advanced = true;
                }
                Err(e) => { self.message = e; return; }
            }
        } else if page != 7 && self.advanced {
            match self.document(cx).and_then(|text| form::fields(&text, cx).map(|fields| (text, fields))) {
                Ok((text, mut fields)) => {
                    form::resolve_log_field(&mut fields, self.config_path.parent().unwrap_or(std::path::Path::new(".")), cx);
                    self.config = toml::from_str(&text).unwrap_or_default();
                    self.original = text; self.fields = fields; self.advanced = false;
                }
                Err(e) => { self.message = e; return; }
            }
        }
        self.page = page;
        cx.notify();
    }
    fn save(&mut self, cx: &mut Context<Self>) {

        if self.diagnostic {
            // Diagnostic windows do not attach to another instance. Refuse offline writes
            // whenever the control pipe exists or its state cannot be determined safely.
            let absent = netclip_core::ipc::pipe_name().ok().is_some_and(|pipe| {
                match std::fs::OpenOptions::new().read(true).write(true).open(pipe) {
                    Err(e) => e.raw_os_error() == Some(2),
                    Ok(_) => false,
                }
            });
            if !absent {
                self.message = "检测到后台或无法确认其状态。请通过正在运行的 Netclip 设置保存。".into();
                cx.notify(); return;
            }
        }
        if self.preview { self.message = "预览模式不会保存配置".into(); cx.notify(); return; }
        let Some(revision) = self.revision.clone() else { return; };
        match self.document(cx).and_then(|text| {
            let config: netclip_core::config::Config = toml::from_str(&text).map_err(|e| e.to_string())?;
            config.validate().map_err(|e| e.to_string())?;
            Ok(text)
        }) {
            Ok(toml) => {
                if let Some(file) = &mut self.offline {
                    if self.status.is_some() {
                        self.message = "后台已连接，请重新加载后通过后台保存".into();
                    } else {
                        match toml.parse::<toml_edit::DocumentMut>() {
                            Ok(doc) => {
                                file.doc = doc;
                                match file.save() {
                                    Ok(()) => { self.saved = toml.clone(); self.message = "离线配置已保存，可以启动后台".into(); },
                                    Err(e) => self.message = e.to_string(),
                                }
                            }
                            Err(e) => self.message = e.to_string(),
                        }
                    }
                } else {
                    self.saving = true; self.send(UiCommand::SaveConfig { toml, revision }); self.message = "正在保存并应用".into();
                }
            }
            Err(e) => self.message = format!("配置无效：{e}"),
        }
        cx.notify();
    }
    fn open_offline(&mut self, cx: &mut Context<Self>) {
        let result = netclip_core::config::ConfigFile::load(&self.config_path);
        match result {
            Ok(file) => {
                let text = file.doc.to_string();
                self.load(text, "offline".into(), cx);
                self.offline = Some(file);
                self.message = "离线配置 · 保存后可启动后台".into();
                self.page = 1;
            }
            Err(e) => self.message = e.to_string(),
        }
        cx.notify();
    }
    fn switch_action(&mut self, action: switch::Action, cx: &mut Context<Self>) {
        match action {
            switch::Action::Field(input) => {
                input.update(cx, |v, cx| {
                    let next = if v.value() == "true" { "false" } else { "true" };
                    v.set_value(next.into(), cx);
                });
                self.message = "设置已修改，请保存后生效。".into();
            }
            switch::Action::Autostart => {
                if self.preview {
                    if let Some(status) = &mut self.status { status.autostart_enabled = !status.autostart_enabled; }
                    self.message = "预览状态已切换，不修改启动项。".into();
                    cx.notify(); return;
                }
                if self.startup_pending { return; }
                if let Some(status) = self.status.as_ref().filter(|s| s.last_error.is_none()) {
                    let enabled = !status.autostart_enabled;
                    self.startup_pending = true;
                    self.startup_expected = Some(enabled);
                    self.send(UiCommand::SetAutostart { enabled });
                    self.message = "请在 Windows 授权提示中确认，正在更新登录任务。".into();
                }
            }
        }
        cx.notify();
    }
    fn reply(&mut self, (command, confirmation, reply): ipc::Reply, cx: &mut Context<Self>) {
        if matches!(command, UiCommand::SetAutostart { .. }) {
            match &reply {
                Ok(UiResponse::Ok) => {
                    self.startup_confirming = true;
                    self.message = "开机启动设置已更新，正在确认状态。".into();
                    let _ = self.tx.send(ipc::Request::ConfirmAutostart);
                }
                Ok(UiResponse::Error { message, .. }) | Err(message) => {
                    self.startup_pending = false;
                    self.startup_confirming = false;
                    self.message = format!("开机启动设置失败：{message}");
                    self.send(UiCommand::GetStatus);
                }
                _ => {
                    self.startup_pending = false;
                    self.startup_confirming = false;
                    self.message = "开机启动设置返回异常，请重新检查状态。".into();
                }
            }
            cx.notify();
            return;
        }
        if self.startup_confirming && confirmation {
            self.startup_confirming = false;
            self.startup_pending = false;
            if !matches!(&reply, Ok(UiResponse::Status(s)) if s.last_error.is_none()) {
                self.message = "无法确认开机启动状态，请检查后台连接。".into();
            } else if matches!(&reply, Ok(UiResponse::Status(s)) if Some(s.autostart_enabled) == self.startup_expected) {
                self.message = "开机启动状态已确认。".into();
            } else { self.message = "开机启动状态与请求不一致，请检查设置。".into(); }
        }
        match reply {
            Ok(UiResponse::Status(status)) => {
                if self.status.as_ref() == Some(&status) && self.error.is_none() && self.revision.is_some() {
                    return;
                }
                self.error = None;
                self.status = Some(status);
                if self.revision.is_none() && !self.loading {
                    self.loading = true;
                    self.send(UiCommand::GetConfig);
                }
            }
            Ok(UiResponse::Config { toml, revision }) => { self.offline = None; self.load(toml, revision, cx); },
            Ok(UiResponse::Ok) => {
                self.message = "操作成功".into();
                if self.saving && matches!(command, UiCommand::SaveConfig { .. }) { self.saving = false; self.send(UiCommand::GetConfig); }
            }
            Ok(UiResponse::Error { message, .. }) => { self.loading = false; self.saving = false; self.message = message; }
            Err(e) => { self.status = None; self.loading = false; self.saving = false; self.error = Some(e); }
        }
        cx.notify();
    }
    fn browse_log(&mut self, input: Entity<input::Input>, window: &Window, cx: &mut Context<Self>) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if self.log_dialog_open { return; }
        let owner = match HasWindowHandle::window_handle(window).ok().map(|h| h.as_raw()) {
            Some(RawWindowHandle::Win32(handle)) => handle.hwnd.get() as usize,
            _ => { self.message = "无法获取窗口句柄。".into(); cx.notify(); return; }
        };
        let base = self.config_path.parent().unwrap_or(std::path::Path::new("."));
        let path = netclip_core::config::resolve_log_path(base, input.read(cx).value());
        self.log_dialog_open = true;
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || { let _ = tx.send_blocking(log_dialog::choose(owner, &path)); });
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update(cx, |view, cx| {
                view.log_dialog_open = false;
                match result {
                    Ok(Ok(Some(path))) => {
                        input.update(cx, |field, cx| field.set_value(path, cx));
                        view.message = "日志路径已修改，请保存并重启后台。".into();
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => view.message = error,
                    Err(_) => view.message = "日志路径对话框未完成。".into(),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    fn launch(&mut self, arg: Option<&str>, cx: &mut Context<Self>) {
        if self.preview { self.message = "预览模式不会启动后台或修改启动项".into(); cx.notify(); return; }
        let path = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("netclip.exe")));
        self.message = match path {
            Some(path) => {
                let mut command = std::process::Command::new(path);
                if arg.is_none() {
                    command.arg("--config").arg(&self.config_path).arg("--hidden");
                }
                if let Some(arg) = arg { command.arg(arg); }
                match command.spawn() { Ok(_) => "已发起后台操作".into(), Err(e) => format!("启动失败：{e}") }
            }
            None => "无法定位后台程序".into(),
        };
        cx.notify();
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        touch::clear_inputs();
        let s = self.scale;
        let (bg, card, fg, muted) = if self.dark { (0x171b24, 0x242b38, 0xe8edf5, 0xaab6c8) }
            else { (0xf1f4f9, 0xffffff, 0x202b3b, 0x53647a) };
        let accent = rgb(0x3978db);
        let page = self.page;
        let mut content = div().id(("content", page)).track_scroll(&self.scrolls[page])
            .on_scroll(cx.listener(move |this, event: &gpui::ScrollEvent, _, _| {
                if event.delta.precise() { this.wheel_targets[page] = None; }
            })).flex_1().min_w_0().h_full().overflow_y_scroll()
            .p(px(22.*s)).flex().flex_col().gap(px(12.*s))
            .child(div().text_size(px(20.*s)).child(PAGES[page]));
        let stacked = f32::from(window.viewport_size().width) < 760. * s;
        if page == 0 {
            let connected = self.status.as_ref().is_some_and(|st| st.connected);
            let paused = self.status.as_ref().is_some_and(|st| st.paused);
            let config = &self.config;
            let local = if config.device.name.is_empty() { "本机".to_owned() } else { config.device.name.clone() };
            let peer = self.status.as_ref().and_then(|st| st.peer.clone()).unwrap_or_else(|| "等待对端".into());
            let badge = if self.status.is_none() { "后台未运行" } else if connected { "已连接" } else { "等待连接" };
            let border = if self.dark { 0x394354 } else { 0xdce2eb };
            content = content
                .child(div().text_color(rgb(muted)).child(if self.preview { "共享概览 · 预览数据" } else { "查看设备连接和共享状态" }))
                .child(div().bg(rgb(card)).border_1().border_color(rgb(border)).rounded_lg().p(px(18.*s))
                    .flex().flex_col().gap(px(14.*s))
                    .child(div().flex().items_center().justify_between()
                        .child(div().text_size(px(19.*s)).child("设备连接"))
                        .child(div().rounded_full().px(px(10.*s)).py(px(5.*s))
                            .bg(if connected && !paused { rgb(0x19805c) } else { rgb(0x68788b) })
                            .text_color(rgb(0xffffff)).child(badge)))
                    .child(div().min_w_0().flex().when(stacked, |el| el.flex_col().items_start())
                        .when(!stacked, |el| el.items_center()).gap(px(12.*s))
                        .child(div().min_w_0().when(stacked, |el| el.w_full()).when(!stacked, |el| el.flex_1()).rounded_md().bg(rgb(bg)).p(px(14.*s)).flex().flex_col().gap(px(4.*s))
                            .child(div().text_color(rgb(muted)).text_size(px(12.*s)).child("本机"))
                            .child(div().min_w_0().truncate().text_size(px(16.*s)).child(local)))
                        .child(div().text_color(rgb(muted)).child(if stacked { "↕" } else { "↔" }))
                        .child(div().min_w_0().when(stacked, |el| el.w_full()).when(!stacked, |el| el.flex_1()).rounded_md().bg(rgb(bg)).p(px(14.*s)).flex().flex_col().gap(px(4.*s))
                            .child(div().text_color(rgb(muted)).text_size(px(12.*s)).child("对端"))
                            .child(div().min_w_0().truncate().text_size(px(16.*s)).child(peer)))));
            content = content.child(div().text_size(px(19.*s)).child("共享服务"));
            let services = [
                ("键鼠", "⌨", config.input.share_mouse || config.input.share_keyboard),
                ("剪贴板", "▤", config.clipboard.enable),
                ("文件", "▣", config.clipboard.enable && config.clipboard.sync_files),
            ];
            content = content.child(div().flex().gap(px(10.*s)).children(services.into_iter().map(|(name, icon, enabled)| {
                let state = if !enabled { "已关闭" } else if paused && name == "键鼠" { "已暂停" } else if connected { "可用" } else { "等待连接" };
                div().flex_1().min_w_0().bg(rgb(card)).border_1().border_color(rgb(border)).rounded_lg().p(px(13.*s))
                    .flex().flex_col().gap(px(6.*s))
                    .child(div().text_size(px(20.*s)).text_color(accent).child(icon))
                    .child(name).child(div().text_size(px(12.*s)).text_color(rgb(muted)).child(state))
            })));
            if let Some(error) = &self.error { content = content.child(div().text_color(rgb(muted)).child(error.clone())); }
            if let Some(status) = &self.status {
                let paused = status.paused;
                content = content.child(div().text_size(px(12.*s)).text_color(rgb(muted)).child(
                    if status.elevated { "后台以管理员权限运行" } else { "后台以普通权限运行，可能无法控制管理员窗口" }
                ));
                content = content.child(div().flex().gap(px(10.*s))
                    .child(div().id("pause").bg(accent).text_color(rgb(0xffffff)).rounded_md().px(px(15.*s)).py(px(8.*s))
                        .child(if paused { "恢复键鼠" } else { "暂停键鼠" }).cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.preview { if let Some(st) = &mut this.status { st.paused = !paused; } cx.notify(); }
                            else { this.send(UiCommand::SetPaused { paused: !paused }); }
                        })))
                    );
                for (index, transfer) in status.pending.iter().enumerate() {
                    let id = transfer.id.clone();
                    let id2 = id.clone();
                    content = content.child(div().id(("transfer", index)).bg(rgb(card)).rounded_lg().p(px(12.*s))
                        .flex().flex_col().gap(px(8.*s))
                        .child(div().min_w_0().truncate().child(format!("待确认 {} · {} 字节", transfer.name, transfer.bytes)))
                        .child(div().flex().gap(px(12.*s))
                            .child(div().id(("allow", index)).cursor_pointer().child("接收")
                                .on_click(cx.listener(move |this, _, _, _| this.send(UiCommand::DecideTransfer { id: id.clone(), allow: true }))))
                            .child(div().id(("deny", index)).cursor_pointer().child("拒绝")
                                .on_click(cx.listener(move |this, _, _, _| this.send(UiCommand::DecideTransfer { id: id2.clone(), allow: false }))))))
                }
                for (index, transfer) in status.progress.iter().enumerate() {
                    let id = transfer.id.clone();
                    let percent = if transfer.total == 0 { 0 } else { (transfer.bytes as f64 / transfer.total as f64 * 100.).clamp(0., 100.) as u32 };
                    content = content.child(div().bg(rgb(card)).rounded_lg().p(px(12.*s)).flex().items_center().gap(px(12.*s))
                        .child(div().flex_1().child(format!("文件传输 · {percent}% · {} / {} 字节", transfer.bytes, transfer.total)))
                        .child(div().id(("cancel-transfer", index)).cursor_pointer().child("取消")
                            .on_click(cx.listener(move |this, _, _, _| this.send(UiCommand::CancelTransfer { id: id.clone() })))));
                }
                if let Some(e) = &status.last_error { content = content.child(e.clone()); }
            } else {
                content = content.child(div().flex().gap(px(10.*s))
                    .child(div().id("launch").bg(accent).text_color(rgb(0xffffff)).rounded_md().px(px(15.*s)).py(px(8.*s))
                        .cursor_pointer().child("启动后台").on_click(cx.listener(|this, _, _, cx| this.launch(None, cx))))
                    .child(div().id("offline").bg(rgb(card)).rounded_md().px(px(15.*s)).py(px(8.*s)).cursor_pointer().child("离线配置")
                        .on_click(cx.listener(|this, _, _, cx| { if !this.preview { this.open_offline(cx); } }))));
            }
        } else if self.revision.is_none() && page != 5 {
            content = content.child("请先连接后台以载入配置。");
        } else if page == 7 {
            content = content.child("逐行编辑完整 TOML，保存时将校验。")
                .child(div().id("add-line").cursor_pointer().child("末尾添加一行")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.lines.push(cx.new(input::Input::new)); cx.notify();
                    })));
            for (i, line) in self.lines.iter().enumerate() {
                content = content.child(div().id(("line", i)).flex().gap(px(6.*s)).items_center()
                    .child(div().w(px(46.*s)).text_color(rgb(muted)).child(format!("{}", i+1)))
                    .child(div().flex_1().bg(rgb(card)).rounded_md().child(line.clone()))
                    .child(div().id(("remove", i)).cursor_pointer().child("删除")
                        .on_click(cx.listener(move |this, _, _, cx| { if i < this.lines.len() { this.lines.remove(i); cx.notify(); } })))
                    .child(div().id(("insert", i)).cursor_pointer().child("插入")
                        .on_click(cx.listener(move |this, _, _, cx| { this.lines.insert(i, cx.new(input::Input::new)); cx.notify(); }))));
            }
        } else {
            if page == 5 {
                let startup_error = self.status.as_ref().and_then(|s| s.last_error.clone());
                let autostart = self.status.as_ref().filter(|s| s.last_error.is_none()).map(|s| s.autostart_enabled);
                content = content.child(div().bg(rgb(card)).rounded_lg().p(px(14.*s)).flex().flex_wrap().items_center().gap(px(12.*s))
                    .child(div().flex_1().flex().flex_col().gap(px(4.*s))
                        .child("登录时以最高权限启动")
                        .child(div().text_size(px(12.*s)).text_color(rgb(muted)).child("更改需管理员授权，用于控制管理员窗口。"))
                    )
                    .child(switch::control("autostart-setting".into(), autostart,
                        autostart.is_none() || self.startup_pending,
                        self.startup_focus.clone(), switch::Action::Autostart, s, self.dark, window, cx)));
                if let Some(error) = startup_error { content = content.child(div().text_color(rgb(muted)).child(error)); }
                content = content.child(div().bg(rgb(card)).rounded_lg().p(px(14.*s)).flex().flex_wrap().items_center().gap(px(12.*s))
                    .child(div().w_full().child("界面主题与显示比例"))
                    .child(div().id("page-theme").cursor_pointer().child(if self.dark { "浅色" } else { "深色" })
                        .on_click(cx.listener(|this, _, window, cx| { this.dark = !this.dark; title_theme(window, this.dark); cx.notify(); })))
                    .children([1.0f32, 1.5, 2.0].into_iter().map(|v| div().id(("page-scale", (v*100.) as usize))
                        .cursor_pointer().rounded_md().px(px(7.*s)).py(px(4.*s))
                        .bg(if self.scale == v { accent } else { rgb(bg) })
                        .child(format!("{}%", (v*100.) as u32))
                        .on_click(cx.listener(move |this, _, _, cx| { this.scale = v; cx.notify(); })))));
            }
            if page == 2 {
                let direction = self.fields.iter().find(|f| f.path == ["layout", "peer_position"])
                    .map(|f| f.input.read(cx).value().to_owned()).unwrap_or_else(|| "right".into());
                let local = || monitor("本机", 0x3978db, s);
                let peer = || monitor("对端", 0x60728a, s);
                let pair = div().flex().items_center().justify_center().gap(px(8.*s))
                    .when(direction == "left", |el| el.child(peer()).child(local()))
                    .when(direction != "left" && direction != "right", |el| el.child(local()))
                    .when(direction == "right", |el| el.child(local()).child(peer()));
                let diagram = div().flex().flex_col().items_center().gap(px(8.*s))
                    .when(direction == "up", |el| el.child(peer()))
                    .child(pair)
                    .when(direction == "down", |el| el.child(peer()));
                let choices = [("left", "左"), ("up", "上"), ("down", "下"), ("right", "右")];
                content = content.child(div().bg(rgb(card)).rounded_lg().p(px(16.*s)).flex().flex_col().gap(px(12.*s))
                    .child("对端相对位置").child(diagram)
                    .child(div().flex().gap(px(8.*s)).children(choices.into_iter().enumerate().map(|(index, (value, label))| {
                        let input = self.fields.iter().find(|f| f.path == ["layout", "peer_position"]).map(|f| f.input.clone());
                        div().id(("direction", index)).cursor_pointer().rounded_md().px(px(13.*s)).py(px(7.*s))
                            .bg(if direction == value { accent } else { rgb(bg) })
                            .when(direction == value, |el| el.text_color(rgb(0xffffff))).child(label)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                if let Some(input) = &input { input.update(cx, |v, cx| v.set_value(value.into(), cx)); cx.notify(); }
                            }))
                    }))));
            }
            for field in self.fields.iter().filter(|f| form::page(&f.path) == page) {
                if field.path == ["layout", "peer_position"] { continue; }
                // These are fixed safety behaviors in the native implementation.
                if field.path.last().map(String::as_str) == Some("verify_sha256") {
                    content = content.child(div().bg(rgb(card)).rounded_lg().p(px(12.*s)).flex().items_center().justify_between()
                        .child("文件完整性校验")
                        .child(div().text_color(rgb(muted)).child("始终启用 · SHA-256")));
                    continue;
                }
                if matches!(field.path.last().map(String::as_str), Some("recapture_on_disconnect" | "backend")) { continue; }
                let input = field.input.clone();
                let value = input.read(cx).value().to_owned();
                let options = form::options(&field.path);
                let control = if field.path == ["logging", "file"] {
                    let browse_input = input.clone();
                    div().w_full().min_w_0().flex().flex_wrap().items_center().gap(px(8.*s))
                        .child(div().flex_1().min_w_0().border_1().border_color(rgb(muted)).rounded_md().child(input.clone()))
                        .child(div().id("browse-log").cursor_pointer().rounded_md().bg(rgb(bg)).px(px(10.*s)).py(px(7.*s))
                            .child("浏览…").on_click(cx.listener(move |this, _, window, cx| this.browse_log(browse_input.clone(), window, cx))))
                        .into_any_element()
                } else if let Some(multiline) = &field.multiline {
                    div().w_full().min_w_0().border_1().border_color(rgb(muted)).rounded_md()
                        .child(multiline.clone()).into_any_element()
                } else if !options.is_empty() {
                    div().flex().flex_wrap().gap(px(4.*s)).children(options.iter().enumerate().map(|(index, (option, label))| {
                        let input = input.clone();
                        let option = *option;
                        div().id(("option", index)).rounded_md().px(px(8.*s)).py(px(6.*s)).cursor_pointer()
                            .bg(if value == option { accent } else { rgb(bg) })
                            .when(value == option, |el| el.text_color(rgb(0xffffff))).child(*label)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                input.update(cx, |v, cx| v.set_value(option.into(), cx)); cx.notify();
                            }))
                    })).into_any_element()
                } else if field.boolean {
                    switch::control(("switch", field.input.entity_id()).into(),
                        match value.as_str() { "true" => Some(true), "false" => Some(false), _ => None },
                        false, field.focus.clone(), switch::Action::Field(input), s, self.dark, window, cx)
                        .into_any_element()
                } else {
                    div().w(px(260.*s)).when(stacked, |el| el.w_full()).min_w_0().flex_shrink(1.).border_1().border_color(rgb(muted)).rounded_md()
                        .child(input).into_any_element()
                };
                content = content.child(div().id(("field", field.input.entity_id())).bg(rgb(card)).rounded_lg().p(px(12.*s)).flex()
                    .when(stacked || field.multiline.is_some() || field.path == ["logging", "file"], |el| el.flex_col().items_start())
                    .when(!stacked && field.multiline.is_none() && field.path != ["logging", "file"], |el| el.items_center()).gap(px(12.*s))
                    .child(div().flex_1().flex().flex_col().gap(px(4.*s))
                        .child(form::label(&field.path))
                        .when(!form::hint(&field.path).is_empty(), |el| el.child(div().text_size(px(12.*s))
                            .text_color(rgb(muted)).child(form::hint(&field.path)))))
                    .child(control)
                    .when(field.path == ["security", "psk"], |el| {
                        let input = field.input.clone();
                        el.child(div().id("copy-psk").cursor_pointer().rounded_md().bg(rgb(bg)).px(px(8.*s)).py(px(6.*s))
                            .child("复制密钥").on_click(cx.listener(move |this, _, _, cx| {
                                if this.preview { this.message = "预览模式不访问剪贴板".into(); }
                                else { input.update(cx, |v, cx| v.copy_secret(cx)); this.message = "密钥已复制".into(); }
                                cx.notify();
                            })))
                    })
                    .when(field.path == ["logging", "file"], |el| {
                        el.child(div().text_size(px(12.*s)).text_color(rgb(muted))
                            .child("请输入完整路径。修改后需保存并重启后台。"))
                    }));
            }
        }
        if page != 0 && self.revision.is_some() {
            content = content.child(div().id("save").bg(accent).text_color(rgb(0xffffff)).rounded_md().px(px(15.*s)).py(px(8.*s))
                .cursor_pointer().child(if self.offline.is_some() { "保存配置" } else { "保存并应用" }).on_click(cx.listener(|this, _, _, cx| this.save(cx))))
                .child(div().id("reload").cursor_pointer().child("重新加载配置")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.status.is_some() { this.loading = true; this.send(UiCommand::GetConfig); cx.notify(); }
                        else if !this.preview { this.open_offline(cx); }
                    })));
        }
        if !self.message.is_empty() { content = content.child(div().text_color(rgb(muted)).child(self.message.clone())); }
        let ns = s;
        div().size_full().track_focus(&self.focus)
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if let Some((page, grab)) = this.scrollbar_drag {
                    if !event.dragging() { this.scrollbar_drag = None; }
                    else if let Some(g) = scrollbar::Geometry::from_handle(this.scroll_handle(page)) {
                        this.wheel_targets[page] = None;
                        let next = g.offset_at(event.position.y.into(), grab);
                        if (next - f32::from(this.scroll_handle(page).offset().y)).abs() > 0.01 {
                            scrollbar::set_offset(this.scroll_handle(page), next);
                            cx.notify();
                        }
                    }
                }
                for input in this.fields.iter().map(|f| &f.input).chain(this.lines.iter()) {
                    if input.read(cx).dragging() {
                        input.update(cx, |input, cx| {
                            if event.dragging() { input.drag_to(event.position, cx); } else { input.end_drag(); }
                        });
                    }
                }
            }))
            .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(|this, _, _, _| {
                this.scrollbar_drag = None;
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.scrollbar_drag = None;
                for input in this.fields.iter().map(|f| &f.input).chain(this.lines.iter()) {
                    if input.read(cx).dragging() { input.update(cx, |input, _| input.end_drag()); }
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.wheel_targets.fill(None);
                let key = &event.keystroke;
                if key.modifiers.control && !key.modifiers.alt && !key.modifiers.shift {
                    if let Ok(n) = key.key.parse::<usize>() {
                        if (1..=PAGES.len()).contains(&n) { this.navigate(n-1, cx); cx.stop_propagation(); }
                    } else if key.key.eq_ignore_ascii_case("s") { this.save(cx); cx.stop_propagation(); }
                } else if key.key == "tab" && !key.modifiers.control && !key.modifiers.alt {
                    if key.modifiers.shift { window.focus_prev(cx); } else { window.focus_next(cx); }
                    cx.stop_propagation();
                }
            }))
            .flex().bg(rgb(bg)).text_color(rgb(fg)).text_size(px(14.*ns)).line_height(px(20.*ns))
            .child(div().id("sidebar").track_scroll(&self.sidebar_scroll)
                .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, _| {
                    if event.delta.precise() { this.wheel_targets[PAGES.len()] = None; }
                })).w(px(if stacked { 90.*ns } else { 178.*ns })).flex_shrink(0.).h_full().overflow_y_scroll().p(px(if stacked { 4.*ns } else { 12.*ns })).flex().flex_col().gap(px(8.*ns)).bg(rgb(card))
                .child(div().flex().items_center().gap(px(9.*ns)).p(px(4.*ns))
                    .child(div().size(px(36.*ns)).rounded_lg().bg(accent).text_color(rgb(0xffffff))
                        .flex().items_center().justify_center().text_size(px(21.*ns)).child("N"))
                    .when(!stacked, |el| el.child(div().flex().flex_col()
                        .child(div().text_size(px(21.*ns)).child("Netclip"))
                        .child(div().text_size(px(11.*ns)).text_color(rgb(muted)).child("共享控制中心")))))
                .child(div().h(px(10.*ns)))
                .children(PAGES.into_iter().enumerate().map(|(i, label)| div().id(("nav", i))
                    .track_focus(&self.nav_focus[i])
                    .when(self.nav_focus[i].is_focused(window), |el| el.border_1().border_color(accent))
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                        if this.nav_focus[i].is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.navigate(i, cx); cx.stop_propagation();
                        }
                    }))
                    .p(px(9.*ns)).rounded_md().cursor_pointer().flex().items_center().gap(px(if stacked { 3.*ns } else { 8.*ns }))
                    .when(page == i, |el| el.bg(accent).text_color(rgb(0xffffff)))
                    .child(gpui::svg().path(icons::PATHS[i]).size(px(if stacked { 13.*ns } else { 17.*ns })).text_color(if page == i { rgb(0xffffff) } else { rgb(muted) })).child(if stacked { ["状态", "设备", "布局", "键鼠", "剪贴板", "通用", "安全", "高级"][i] } else { label })
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(i, cx)))))
                .child(div().flex_1())
                .when(!stacked, |el| el.child(div().text_size(px(12.*ns)).text_color(rgb(muted)).child("外观")))
                .when(!stacked, |el| el.child(div().text_size(px(11.*ns)).text_color(rgb(muted)).child("Ctrl+1–8 切换页面 · Ctrl+S 保存 · Tab 切换焦点")))
                .child(div().id("theme").cursor_pointer().rounded_md().bg(rgb(bg)).px(px(9.*ns)).py(px(6.*ns))
                    .child(if stacked { if self.dark { "☀" } else { "☾" } } else if self.dark { "切换浅色" } else { "切换深色" })
                    .on_click(cx.listener(|this, _, window, cx| { this.dark = !this.dark; title_theme(window, this.dark); cx.notify(); })))
                )
            .child(content)
            .child({
                let handle = self.scrolls[page].clone();
                let dark = self.dark;
                div().id(("scrollbar", page)).w(px(18.*s)).h_full().flex_shrink(0.)
                    .child(gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                        scrollbar::paint(bounds, &handle, dark, s, window);
                    }).size_full())
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        let handle = this.scroll_handle(page);
                        let Some(g) = scrollbar::Geometry::from_handle(handle) else { return };
                        let y = f32::from(event.position.y);
                        let thumb_top = g.thumb_top(handle.offset().y.into());
                        let grab = if y >= thumb_top && y <= thumb_top + g.thumb { y - thumb_top } else { g.thumb / 2. };
                        this.wheel_targets[page] = None;
                        scrollbar::set_offset(this.scroll_handle(page), g.offset_at(y, grab));
                        this.scrollbar_drag = Some((page, grab));
                        cx.notify();
                    }))
            })
    }
}

fn args_for_connections() -> bool { std::env::args().any(|a| a == "--connections") }
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let config_path = args.windows(2).find(|w| w[0] == "--config").map(|w| std::path::PathBuf::from(&w[1]))
        .or_else(|| std::env::var_os("NETCLIP_CONFIG").map(std::path::PathBuf::from))
        .unwrap_or_else(|| std::env::current_exe().unwrap_or_default().with_file_name("config.toml"));
    let config_path = std::path::absolute(config_path).unwrap_or_default();
    let offline_only = args.iter().any(|a| a == "--offline")
        || (cfg!(debug_assertions) && std::env::current_exe().ok()
            .and_then(|p| p.file_stem().map(|s| s == "netclip-settings-offline-test")).unwrap_or(false));
    let preview = std::env::args().any(|a| a == "--preview")
        || std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s == "netclip-settings-preview")).unwrap_or(false);
    if let Some(error) = startup_error::StartupError::from_args(&args, config_path.clone()) {
        application().run(move |cx: &mut App| {
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(500.), px(410.)), cx);
            cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions { title: Some("Netclip 启动失败".into()), ..Default::default() }),
                ..Default::default() }, |_, cx| cx.new(|_| error)).expect("open startup error window");
            cx.activate(true);
        });
        return;
    }
    application().with_assets(icons::Icons).run(move |cx: &mut App| {
        input::bind(cx);
        multiline::bind(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let (tx, replies) = if preview || offline_only {
            let (tx, _) = mpsc::channel();
            let (_, replies) = async_channel::unbounded();
            (tx, replies)
        } else { ipc::start() };
        let narrow = preview && std::env::args().any(|a| a == "--narrow");
        let bounds = Bounds::centered(None, size(px(if narrow { 680. } else { 900. }), px(660.)), cx);
        cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions { title: Some("Netclip 设置".into()), ..Default::default() }),
            ..Default::default() },
            |window, cx| {
                let (pan_tx, pan_rx) = async_channel::unbounded();
                let touch_ready = touch::install(window, pan_tx);
                let view = cx.new(|cx| Settings { focus: cx.focus_handle(),
                    nav_focus: (0..PAGES.len()).map(|_| cx.focus_handle().tab_stop(true)).collect(),
                    startup_focus: cx.focus_handle().tab_stop(true), startup_pending: false, startup_confirming: false, startup_expected: None, log_dialog_open: false,
                    preview, diagnostic: args_for_connections(), config_path: config_path.clone(), tx, status: None, error: None, revision: None,
                    original: String::new(), config: Default::default(),
                    scrolls: (0..PAGES.len()).map(|_| gpui::ScrollHandle::new()).collect(),
                    sidebar_scroll: gpui::ScrollHandle::new(),
                    wheel_targets: vec![None; PAGES.len()+1], wheel_running: false, scrollbar_drag: None,
                    saved: String::new(), close_prompt: false, fields: vec![], lines: vec![], page: 0, scale: 1., dark: false,
                    loading: false, saving: false, offline: None, advanced: false,
                    message: if touch_ready { String::new() } else { "触屏滚动初始化失败，可使用滚轮滚动".into() } });
                view.update(cx, |_, cx| {
                    cx.observe_window_activation(window, |view, window, _| {
                        if !window.is_window_active() { view.scrollbar_drag = None; }
                    }).detach();
                });
                let focus = view.read(cx).focus.clone();
                window.focus(&focus, cx);
                let close_view = view.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    let Some(view) = close_view.upgrade() else { return true; };
                    let state = view.read(cx);
                    if state.preview || state.revision.is_none() || state.document(cx).is_ok_and(|d| d == state.saved) { return true; }
                    if state.close_prompt { return false; }
                    view.update(cx, |state, cx| { state.close_prompt = true; cx.notify(); });
                    let answer = window.prompt(gpui::PromptLevel::Warning, "配置尚未保存", Some("关闭窗口将丢弃当前编辑。"),
                        &[gpui::PromptButton::cancel("继续编辑"), gpui::PromptButton::ok("丢弃并退出")], cx);
                    let handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        let discard = answer.await.ok() == Some(1);
                        let _ = handle.update(cx, |_, window, cx| {
                            view.update(cx, |state, cx| { state.close_prompt = false; cx.notify(); });
                            if discard { window.remove_window(); }
                        });
                    }).detach();
                    false
                });
                if args_for_connections() {
                    view.update(cx, |view, cx| { view.open_offline(cx); view.message = "启动诊断 · 离线编辑。若检测到后台运行，将禁止离线保存。".into(); });
                }
                if preview {
                    view.update(cx, |view, cx| {
                        view.status = Some(UiStatus { connected: true, peer: Some("预览设备".into()),
                            paused: false, autostart_enabled: std::env::args().any(|a| a == "--preview-autostart-on"), elevated: false, pending: vec![], progress: vec![], last_error: None });
                        let fixture = if std::env::args().any(|a| a == "--config") {
                            std::fs::read_to_string(&config_path).ok()
                        } else { None };
                        view.load(fixture.unwrap_or_else(|| "[device]\nname = \"预览设备\"\n[security]\npsk = \"preview-only\"\n".into()), "preview".into(), cx);
                    });
                }
                view.update(cx, |_, cx| {
                    cx.spawn(async move |this, cx| {
                        while let Ok(mut pan) = pan_rx.recv().await {
                            // Coalesce pending pointer updates while preserving all pixel displacement.
                            let mut batch = vec![];
                            while let Ok(next) = pan_rx.try_recv() {
                                if next.x == pan.x && next.y == pan.y && next.wheel == pan.wheel { pan.dy += next.dy; }
                                else { batch.push(pan); pan = next; }
                            }
                            batch.push(pan);
                            if this.update(cx, |view, cx| {
                                let mut changed = false;
                                for pan in batch {
                                    let index = if touch::contains(&view.sidebar_scroll, pan.x, pan.y) { Some(PAGES.len()) }
                                        else if touch::contains(&view.scrolls[view.page], pan.x, pan.y) { Some(view.page) } else { None };
                                    if let Some(index) = index {
                                        if pan.wheel { view.wheel(index, pan.dy, cx); }
                                        else {
                                            view.wheel_targets[index] = None;
                                            changed |= touch::scroll_pixels(view.scroll_handle(index), pan.dy);
                                        }
                                    }
                                }
                                if changed { cx.notify(); }
                            }).is_err() { break; }
                        }
                    }).detach();
                    cx.spawn(async move |this, cx| {
                        while let Ok(reply) = replies.recv().await {
                            if this.update(cx, |view, cx| view.reply(reply, cx)).is_err() { break; }
                        }
                    }).detach();
                });
                view
            }).expect("open settings window");
        cx.activate(true);
    });
}











