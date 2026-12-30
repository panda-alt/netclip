use gpui::{ Context, IntoElement, Render, Window, div, prelude::*, px, rgb};
use std::path::PathBuf;

pub struct StartupError {
    kind: String,
    port: u16,
    code: i32,
    service: String,
    config: PathBuf,
    expanded: bool,
    copied: bool,
    dark: bool,
}
impl StartupError {
    pub fn from_args(args: &[String], config: PathBuf) -> Option<Self> {
        let i = args.iter().position(|a| a == "--startup-error")?;
        let kind = args.get(i+1).filter(|s| matches!(s.as_str(), "occupied" | "bind" | "startup" | "config"))
            .cloned().unwrap_or_else(|| "startup".into());
        Some(Self { kind, port: args.get(i+2).and_then(|s|s.parse().ok()).unwrap_or(0),
            code: args.get(i+3).and_then(|s|s.parse().ok()).unwrap_or(0),
            service: args.get(i+4).filter(|s| matches!(s.as_str(), "输入" | "剪贴板" | "文件")).cloned().unwrap_or_else(|| "网络".into()), config,
            expanded: false, copied: false, dark: false })
    }
    fn details(&self) -> String {
        if self.port != 0 {
            format!("{} TCP · 端口 {} · Windows 错误 {}", self.service, self.port, self.code)
        } else {
            format!("启动失败 · Windows 错误 {}", self.code)
        }
    }
}
impl Render for StartupError {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (bg, card, fg, muted, border) = if self.dark {
            (0x171b24, 0x242b38, 0xe8edf5, 0xaab6c8, 0x394354)
        } else { (0xf1f4f9, 0xffffff, 0x202b3b, 0x53647a, 0xdce2eb) };
        let occupied = self.kind == "occupied";
        let description = if occupied {
            format!("{}端口 {} 已被占用。可能已有 Netclip 实例运行，或其他程序正在使用此端口。", self.service, self.port)
        } else if self.kind == "bind" {
            format!("无法监听端口 {}。请检查网络地址和端口设置。", self.port)
        } else if self.kind == "config" { "无法读取或验证配置。请打开连接设置检查配置文件。".into() }
        else { "后台未能启动。请检查配置和运行环境，或打开设置进行检查。".into() };
        div().size_full().overflow_hidden().bg(rgb(bg)).text_color(rgb(fg)).text_size(px(14.))
            .p(px(18.)).flex().flex_col().gap(px(12.))
            .child(div().flex_shrink(0.).flex().items_center().gap(px(12.))
                .child(div().size(px(38.)).rounded_lg().bg(rgb(0x3978db)).text_color(rgb(0xffffff))
                    .flex().items_center().justify_center().text_size(px(22.)).child("N"))
                .child(div().flex().flex_col().child(div().text_size(px(17.)).child("Netclip"))
                    .child(div().text_size(px(12.)).text_color(rgb(muted)).child("启动诊断")))
                .child(div().flex_1())
                .child(div().id("theme").cursor_pointer().text_color(rgb(muted)).child(if self.dark { "浅色" } else { "深色" })
                    .on_click(cx.listener(|this, _, _, cx| { this.dark = !this.dark; cx.notify(); }))))
            .child(div().id("diagnostic-content").flex_1().min_h_0().overflow_y_scroll()
                .flex().flex_col().gap(px(10.))
                .child(div().bg(rgb(card)).border_1().border_color(rgb(border)).rounded_lg()
                    .p(px(14.)).flex().flex_col().gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(rgb(0xad492b)).child("●  启动失败"))
                    .child(div().text_size(px(21.)).child(if occupied { "网络端口已被占用" } else { "后台无法启动" }))
                    .child(div().text_color(rgb(muted)).child(description))
                    .when(occupied, |el| el.child(div().text_size(px(13.)).text_color(rgb(muted))
                        .child("请先检查系统托盘中是否已有 Netclip。若需要，可在连接设置中检查端口。"))))
                .child(div().id("details").cursor_pointer().text_color(rgb(0x3978db))
                    .child(if self.expanded { "收起技术详情" } else { "展开技术详情" })
                    .on_click(cx.listener(|this, _, _, cx| { this.expanded = !this.expanded; cx.notify(); })))
                .when(self.expanded, |el| el.child(div().bg(rgb(card)).rounded_md().p(px(10.))
                    .flex().items_center().justify_between().gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(rgb(muted)).child(self.details()))
                    .child(div().id("copy").cursor_pointer().text_color(rgb(0x3978db))
                        .child(if self.copied { "已复制" } else { "复制" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(this.details()));
                            this.copied = true; cx.notify();
                        }))))))
            .child(div().flex_shrink(0.).flex().justify_end().gap(px(10.))
                .child(div().id("close").cursor_pointer().rounded_md().border_1().border_color(rgb(border))
                    .px(px(16.)).py(px(8.)).child("关闭")
                    .on_click(cx.listener(|_, _, window, _| window.remove_window())))
                .child(div().id("settings").cursor_pointer().rounded_md().bg(rgb(0x3978db)).text_color(rgb(0xffffff))
                    .px(px(16.)).py(px(8.)).child("打开连接设置")
                    .on_click(cx.listener(|this, _, window, _| {
                        if let Ok(exe) = std::env::current_exe() {
                            if std::process::Command::new(exe).arg("--offline").arg("--connections").arg("--config").arg(&this.config).spawn().is_ok() {
                                window.remove_window();
                            }
                        }
                    }))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_only_supported_diagnostics() {
        let args = ["app", "--startup-error", "occupied", "49001", "10048", "输入"].map(String::from);
        let e = StartupError::from_args(&args, PathBuf::from("fixture.toml")).unwrap();
        assert_eq!(e.port, 49001);
        assert_eq!(e.code, 10048);
        assert!(e.details().contains("输入 TCP"));
        let invalid = ["app", "--startup-error", "secret", "999999999", "bad", "secret"].map(String::from);
        let e = StartupError::from_args(&invalid, PathBuf::from("fixture.toml")).unwrap();
        assert_eq!(e.kind, "startup");
        assert_eq!(e.port, 0);
        assert_eq!(e.service, "网络");
        assert!(!e.details().contains("secret"));
    }
}
