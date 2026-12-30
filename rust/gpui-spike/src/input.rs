use std::{ops::Range, panic::Location};
use gpui::{actions, KeyBinding, App, Bounds, Context, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, InspectorElementId,
    LayoutId, Pixels, Point, ShapedLine, Style, TextAlign, TextRun, UTF16Selection,
    Window, div, fill, point, prelude::*, px, relative, rgb};
actions!(spike_input, [Backspace, Delete, Left, Right, SelectAll, Paste, Copy, Cut, Home, End, SelectLeft, SelectRight, SelectHome, SelectEnd]);
fn byte_at_utf16(value: &str, n: usize) -> usize {
    let mut units = 0;
    for (i, c) in value.char_indices() {
        if units + c.len_utf16() > n { return i; }
        units += c.len_utf16();
    }
    value.len()
}
fn extend_range(anchor: usize, end: usize) -> Range<usize> { anchor.min(end)..anchor.max(end) }
pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("SpikeInput")),
        KeyBinding::new("delete", Delete, Some("SpikeInput")),
        KeyBinding::new("left", Left, Some("SpikeInput")),
        KeyBinding::new("right", Right, Some("SpikeInput")),
        KeyBinding::new("ctrl-a", SelectAll, Some("SpikeInput")),
        KeyBinding::new("ctrl-v", Paste, Some("SpikeInput")),
        KeyBinding::new("ctrl-c", Copy, Some("SpikeInput")),
        KeyBinding::new("ctrl-x", Cut, Some("SpikeInput")),
        KeyBinding::new("home", Home, Some("SpikeInput")),
        KeyBinding::new("end", End, Some("SpikeInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("SpikeInput")),
        KeyBinding::new("shift-right", SelectRight, Some("SpikeInput")),
        KeyBinding::new("shift-home", SelectHome, Some("SpikeInput")),
        KeyBinding::new("shift-end", SelectEnd, Some("SpikeInput")),
    ]);
}
pub struct Input {
    focus: FocusHandle, value: String, selected: Range<usize>, marked: Option<Range<usize>>,
    layout: Option<ShapedLine>, bounds: Option<Bounds<Pixels>>, offset: Pixels, secret: bool,
    anchor: Option<usize>, dragging: bool,
}
impl Input {
    pub fn with_value(value: String, cx: &mut Context<Self>) -> Self {
        let end = value.len();
        Self { focus: cx.focus_handle().tab_stop(true), value, selected: end..end, marked: None,
            layout: None, bounds: None, offset: px(0.), secret: false, anchor: None, dragging: false }
    }
    pub fn new(cx: &mut Context<Self>) -> Self { Self::with_value(String::new(), cx) }
    pub fn set_secret(&mut self, secret: bool) { self.secret = secret; }
    pub fn copy_secret(&self, cx: &mut Context<Self>) {
        if self.secret { cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.value.clone())); }
    }
    pub fn dragging(&self) -> bool { self.dragging }
    pub fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let (Some(bounds), Some(line)) = (self.bounds, self.layout.as_ref()) {
            let n = self.value_index(line.closest_index_for_x(position.x - bounds.left() + self.offset));
            self.extend(n); cx.notify();
        }
    }
    pub fn end_drag(&mut self) { self.dragging = false; }
    pub fn value(&self) -> &str { &self.value }
    pub fn set_value(&mut self, value: String, cx: &mut Context<Self>) {
        let end = value.len(); self.value = value; self.selected = end..end; self.anchor = None; self.marked = None; cx.notify();
    }
    fn display_index(&self, byte: usize) -> usize {
        if self.secret { self.value[..byte].chars().count() * "•".len() } else { byte }
    }
    fn value_index(&self, display: usize) -> usize {
        if self.secret { self.value.char_indices().nth(display / "•".len()).map_or(self.value.len(), |(i, _)| i) } else { display }
    }
    fn previous(&self, n: usize) -> usize { self.value[..n].char_indices().last().map_or(0, |(i, _)| i) }
    fn next(&self, n: usize) -> usize { self.value[n..].chars().next().map_or(n, |c| n + c.len_utf8()) }
    fn extend(&mut self, end: usize) {
        let anchor = *self.anchor.get_or_insert(self.selected.start);
        self.selected = extend_range(anchor, end);
    }
    fn move_to(&mut self, end: usize) { self.selected = end..end; self.anchor = None; }
    fn copy(&self, cx: &mut Context<Self>) {
        if !self.secret && !self.selected.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.value[self.selected.clone()].to_owned()));
        }
    }
    fn erase(&mut self, backward: bool, cx: &mut Context<Self>) {
        let r = if !self.selected.is_empty() { self.selected.clone() } else if backward {
            self.previous(self.selected.start)..self.selected.start
        } else { self.selected.end..self.next(self.selected.end) };
        let at = r.start; self.value.replace_range(r, ""); self.selected = at..at; self.anchor = None; self.marked = None; cx.notify();
    }
    fn byte(&self, n: usize) -> usize {
        byte_at_utf16(&self.value, n)
    }
    fn units(&self, n: usize) -> usize { self.value[..n.min(self.value.len())].encode_utf16().count() }
    fn range(&self, r: Range<usize>) -> Range<usize> { self.byte(r.start)..self.byte(r.end) }
    fn utf(&self, r: &Range<usize>) -> Range<usize> { self.units(r.start)..self.units(r.end) }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn utf16_boundaries_and_selection_replacement() {
        let mut value = "中😀文".to_owned();
        assert_eq!(byte_at_utf16(&value, 1), 3);
        assert_eq!(byte_at_utf16(&value, 2), 3);
        assert_eq!(byte_at_utf16(&value, 3), 7);
        let range = extend_range(byte_at_utf16(&value, 3), byte_at_utf16(&value, 1));
        value.replace_range(range, "字");
        assert_eq!(value, "中字文");
    }
    #[test] fn selection_can_cross_anchor_in_both_directions() {
        assert_eq!(extend_range(4, 1), 1..4);
        assert_eq!(extend_range(4, 6), 4..6);
        assert_eq!(extend_range(4, 4), 4..4);
    }
}
impl Focusable for Input {
    fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() }
}
impl EntityInputHandler for Input {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r = self.range(r); *actual = Some(self.utf(&r)); Some(self.value[r].to_owned())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.utf(&self.selected), reversed: self.anchor == Some(self.selected.end) && !self.selected.is_empty() })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = self.range(r); self.anchor = None; cx.notify();
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { Some(self.value.encode_utf16().count()) }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> { self.marked.as_ref().map(|r| self.utf(r)) }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) { self.marked = None; cx.notify(); }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.range(r)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        let end = r.start + text.len(); self.value.replace_range(r, text); self.selected = end..end; self.anchor = None; self.marked = None; cx.notify();
    }
    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, selection: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.range(r)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        let start = r.start; let units = self.units(start); self.value.replace_range(r, text);
        self.marked = (!text.is_empty()).then_some(start..start + text.len());
        self.selected = selection.map(|s| self.range(units + s.start..units + s.end)).unwrap_or(start + text.len()..start + text.len()); cx.notify();
    }
    fn bounds_for_range(&mut self, r: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let line = self.layout.as_ref()?; let r = self.range(r);
        Some(Bounds::from_corners(point(bounds.left() - self.offset + line.x_for_index(self.display_index(r.start)), bounds.top()),
            point(bounds.left() - self.offset + line.x_for_index(self.display_index(r.end)), bounds.bottom())))
    }
    fn selection_bounds_for_range(&mut self, r: Range<usize>, b: Bounds<Pixels>, w: &mut Window, cx: &mut Context<Self>) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(r,b,w,cx).into_iter().collect()
    }
    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let p = self.bounds?.localize(&p)?;
        Some(self.units(self.value_index(self.layout.as_ref()?.closest_index_for_x(p.x + self.offset))))
    }
}
pub struct InputLine(pub Entity<Input>);
impl Element for InputLine {
    type RequestLayoutState = ();
    type PrepaintState = Option<ShapedLine>;
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static Location<'static>> { None }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default(); style.size.width = relative(1.).into(); style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Option<ShapedLine> {
        let input = self.0.read(cx); let style = window.text_style();
        let text: gpui::SharedString = if input.secret { "•".repeat(input.value.chars().count()).into() } else { input.value.clone().into() };
        let run = TextRun { len: text.len(), font: style.font(), color: style.color, background_color: None, underline: None, strikethrough: None };
        Some(window.text_system().shape_line(text, style.font_size.to_pixels(window.rem_size()), &[run], None))
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), state: &mut Option<ShapedLine>, window: &mut Window, cx: &mut App) {
        crate::touch::input_bounds(Bounds::from_corners(
            point(bounds.left() - px(7.), bounds.top() - px(4.)),
            point(bounds.right() + px(7.), bounds.bottom() + px(4.))));
        let input = self.0.read(cx); let focus = input.focus.clone(); let line = state.take().unwrap();
        let active = if input.anchor == Some(input.selected.end) { input.selected.start } else { input.selected.end };
        let cursor_x = line.x_for_index(input.display_index(active));
        let mut offset = if focus.is_focused(window) { input.offset } else { px(0.) };
        let width = bounds.size.width; let margin = px(2.);
        if focus.is_focused(window) {
            if cursor_x < offset { offset = cursor_x; }
            if cursor_x + margin > offset + width { offset = cursor_x + margin - width; }
        }
        if offset < px(0.) { offset = px(0.); }
        let selection = (line.x_for_index(input.display_index(input.selected.start)), line.x_for_index(input.display_index(input.selected.end)));
        let selected = !input.selected.is_empty(); let origin = point(bounds.left() - offset, bounds.top());
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            if focus.is_focused(window) && selected {
                window.paint_quad(fill(Bounds::from_corners(point(origin.x + selection.0, bounds.top()), point(origin.x + selection.1, bounds.bottom())), rgb(0x9abcf1)));
            }
            line.paint(origin, window.line_height(), TextAlign::Left, None, window, cx).ok();
            if focus.is_focused(window) {
                let x = origin.x + cursor_x;
                window.paint_quad(fill(Bounds::from_corners(point(x, bounds.top()), point(x + px(1.), bounds.bottom())), rgb(0x3978db)));
            }
        });
        self.0.update(cx, |input, _| { input.layout = Some(line); input.bounds = Some(bounds); input.offset = offset; });
    }
}
impl Render for Input {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().id(("input", cx.entity_id())).key_context("SpikeInput").track_focus(&self.focus).px(px(7.)).py(px(4.)).child(InputLine(cx.entity()))
            .on_action(cx.listener(|this, _: &Backspace, _, cx| this.erase(true, cx)))
            .on_action(cx.listener(|this, _: &Delete, _, cx| this.erase(false, cx)))
            .on_action(cx.listener(|this, _: &Left, _, cx| {
                let n = if this.selected.is_empty() { this.previous(this.selected.start) } else { this.selected.start };
                this.move_to(n); cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Right, _, cx| {
                let n = if this.selected.is_empty() { this.next(this.selected.end) } else { this.selected.end };
                this.move_to(n); cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| { this.selected = 0..this.value.len(); this.anchor = Some(0); cx.notify(); }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &Cut, _, cx| {
                if !this.secret && !this.selected.is_empty() { this.copy(cx); this.erase(false, cx); }
            }))
            .on_action(cx.listener(|this, _: &Home, _, cx| { this.move_to(0); cx.notify(); }))
            .on_action(cx.listener(|this, _: &End, _, cx| { this.move_to(this.value.len()); cx.notify(); }))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| {
                let end = this.anchor.map_or(this.selected.end, |a| if a == this.selected.start { this.selected.end } else { this.selected.start });
                this.extend(this.previous(end)); cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| {
                let end = this.anchor.map_or(this.selected.end, |a| if a == this.selected.start { this.selected.end } else { this.selected.start });
                this.extend(this.next(end)); cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectHome, _, cx| { this.extend(0); cx.notify(); }))
            .on_action(cx.listener(|this, _: &SelectEnd, _, cx| { this.extend(this.value.len()); cx.notify(); }))
            .on_action(cx.listener(|this, _: &Paste, window, cx| {
                if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    this.replace_text_in_range(None, &t.replace(['\r', '\n'], " "), window, cx);
                }
            }))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                let n = this.bounds.and_then(|b| b.localize(&event.position))
                    .and_then(|p| this.layout.as_ref().map(|l| this.value_index(l.closest_index_for_x(p.x + this.offset))))
                    .unwrap_or(this.value.len());
                if event.modifiers.shift { this.extend(n); } else { this.move_to(n); this.anchor = Some(n); }
                this.dragging = true; cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.dragging && event.dragging() {
                    if let Some(bounds) = this.bounds {
                        let x = event.position.x - bounds.left() + this.offset;
                        if let Some(line) = &this.layout {
                            let n = this.value_index(line.closest_index_for_x(x));
                            this.extend(n); cx.notify();
                        }
                    }
                } else { this.dragging = false; }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, _| { this.dragging = false; }))
            .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(|this, _, _, _| { this.dragging = false; }))
    }
}
