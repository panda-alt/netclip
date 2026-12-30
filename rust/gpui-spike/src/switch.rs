use gpui::{div, prelude::*, px, rgb, Context, FocusHandle, Window};
use crate::Settings;
use gpui::IntoElement;

#[derive(Clone)]
pub enum Action {
    Field(gpui::Entity<crate::input::Input>),
    Autostart,
}

pub fn control(
    id: gpui::ElementId, state: Option<bool>, disabled: bool, focus: FocusHandle,
    action: Action, scale: f32, dark: bool, window: &Window, cx: &mut Context<Settings>,
) -> impl IntoElement {
    let s = scale;
    let focused = focus.is_focused(window);
    let on = state == Some(true);
    let track = if on { 0x2864bc } else if dark { 0x515e70 } else { 0x68788b };
    let label = match state { Some(true) => "已开启", Some(false) => "已关闭", None => "状态未知" };
    let key_action = action.clone();
    div().id(id).track_focus(&focus).flex().items_center().gap(px(8.*s))
        .min_h(px(36.*s)).px(px(5.*s)).rounded_md()
        .border_1().border_color(if focused { rgb(0x3978db) } else { rgb(if dark {0x242b38} else {0xffffff}) })
        .when(!disabled, |el| el.cursor_pointer())
        .child(div().w(px(44.*s)).h(px(24.*s)).rounded_full().bg(rgb(track))
            .p(px(3.*s)).flex().items_center()
            .when(on, |el| el.justify_end())
            .child(div().size(px(18.*s)).rounded_full().bg(rgb(0xffffff))))
        .child(label)
        .on_click(cx.listener(move |this, event, window, cx| {
            if !disabled && !matches!(event, gpui::ClickEvent::Keyboard(_)) {
                window.focus(&focus, cx);
                this.switch_action(action.clone(), cx);
            }
        }))
        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
            if focused && !disabled && matches!(event.keystroke.key.as_str(), "space" | "enter") {
                if !event.is_held { this.switch_action(key_action.clone(), cx); }
                cx.stop_propagation();
            }
        }))
}
