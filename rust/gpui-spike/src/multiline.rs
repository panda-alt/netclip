use std::{ops::Range, panic::Location};
use gpui::{actions, KeyBinding, App, Bounds, Context, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, InspectorElementId,
    LayoutId, Pixels, Point, ShapedLine, Style, TextAlign, TextRun, UTF16Selection,
    Window, div, fill, point, prelude::*, px, relative, rgb};
actions!(multiline_input, [Backspace, Delete, Left, Right, Up, Down, SelectAll, Paste, Copy, Cut, Home, End, SelectLeft, SelectRight, SelectUp, SelectDown, SelectHome, SelectEnd, Newline]);
pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("Multiline")),
        KeyBinding::new("delete", Delete, Some("Multiline")),
        KeyBinding::new("left", Left, Some("Multiline")),
        KeyBinding::new("right", Right, Some("Multiline")),
        KeyBinding::new("up", Up, Some("Multiline")),
        KeyBinding::new("down", Down, Some("Multiline")),
        KeyBinding::new("enter", Newline, Some("Multiline")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Multiline")),
        KeyBinding::new("ctrl-v", Paste, Some("Multiline")),
        KeyBinding::new("ctrl-c", Copy, Some("Multiline")),
        KeyBinding::new("ctrl-x", Cut, Some("Multiline")),
        KeyBinding::new("home", Home, Some("Multiline")),
        KeyBinding::new("end", End, Some("Multiline")),
        KeyBinding::new("shift-left", SelectLeft, Some("Multiline")),
        KeyBinding::new("shift-right", SelectRight, Some("Multiline")),
        KeyBinding::new("shift-up", SelectUp, Some("Multiline")),
        KeyBinding::new("shift-down", SelectDown, Some("Multiline")),
        KeyBinding::new("shift-home", SelectHome, Some("Multiline")),
        KeyBinding::new("shift-end", SelectEnd, Some("Multiline")),
    ]);
}
fn byte_at_utf16(value: &str, n: usize) -> usize {
    let mut units = 0;
    for (i, c) in value.char_indices() {
        if units + c.len_utf16() > n { return i; }
        units += c.len_utf16();
    }
    value.len()
}
pub struct Multiline {
    focus: FocusHandle, value: String, selected: Range<usize>, marked: Option<Range<usize>>,
    lines: Vec<(usize, ShapedLine)>, bounds: Option<Bounds<Pixels>>, line_height: Pixels,
    scroll: Pixels, horizontal: Pixels, anchor: Option<usize>, dragging: bool, reveal: bool,
}
impl Multiline {
    pub fn with_value(value: String, cx: &mut Context<Self>) -> Self {
        let end = value.len();
        Self { focus: cx.focus_handle().tab_stop(true), value, selected: end..end, marked: None,
            lines: Vec::new(), bounds: None, line_height: px(20.), scroll: px(0.), horizontal: px(0.),
            anchor: None, dragging: false, reveal: true }
    }
    pub fn value(&self) -> &str { &self.value }

    fn active(&self) -> usize {
        if self.anchor == Some(self.selected.end) { self.selected.start } else { self.selected.end }
    }
    fn previous(&self, n: usize) -> usize { self.value[..n].char_indices().last().map_or(0, |(i, _)| i) }
    fn next(&self, n: usize) -> usize { self.value[n..].chars().next().map_or(n, |c| n + c.len_utf8()) }
    fn home(&self, n: usize) -> usize { self.value[..n].rfind('\n').map_or(0, |i| i + 1) }
    fn end(&self, n: usize) -> usize { self.value[n..].find('\n').map_or(self.value.len(), |i| n + i) }
    fn extend(&mut self, end: usize) {
        let anchor = *self.anchor.get_or_insert(self.selected.start);
        self.selected = anchor.min(end)..anchor.max(end); self.reveal = true;
    }
    fn move_to(&mut self, end: usize) { self.selected = end..end; self.anchor = None; self.reveal = true; }
    fn copy(&self, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.value[self.selected.clone()].to_owned()));
        }
    }
    fn erase(&mut self, backward: bool, cx: &mut Context<Self>) {
        let r = if !self.selected.is_empty() { self.selected.clone() } else if backward {
            self.previous(self.selected.start)..self.selected.start
        } else { self.selected.end..self.next(self.selected.end) };
        let at = r.start; self.value.replace_range(r, ""); self.lines.clear(); self.move_to(at); self.marked = None; cx.notify();
    }
    fn byte(&self, n: usize) -> usize { byte_at_utf16(&self.value, n) }
    fn units(&self, n: usize) -> usize { self.value[..n.min(self.value.len())].encode_utf16().count() }
    fn range(&self, r: Range<usize>) -> Range<usize> { self.byte(r.start)..self.byte(r.end) }
    fn utf(&self, r: &Range<usize>) -> Range<usize> { self.units(r.start)..self.units(r.end) }
    fn locate(&self, n: usize) -> Option<(usize, Pixels)> {
        let i = self.lines.iter().rposition(|(start, _)| *start <= n)?;
        let (start, line) = &self.lines[i];
        let local = n.saturating_sub(*start).min(self.end(*start) - *start);
        Some((i, line.x_for_index(local)))
    }
    fn at_point(&self, p: Point<Pixels>) -> usize {
        let Some(b) = self.bounds else { return self.value.len() };
        let y: f32 = (p.y - b.top() + self.scroll).into();
        let h: f32 = self.line_height.into();
        let i = ((y / h).floor().max(0.) as usize).min(self.lines.len().saturating_sub(1));
        self.lines.get(i).map_or(self.value.len(), |(start, line)| {
            let x = p.x - b.left() + self.horizontal;
            (*start + line.closest_index_for_x(x)).min(self.end(*start))
        })
    }
    fn vertical(&self, down: bool) -> usize {
        let n = self.active();
        let Some((i, x)) = self.locate(n) else { return n };
        let j = if down { i + 1 } else if i > 0 { i - 1 } else { return n };
        self.lines.get(j).map_or(n, |(start, line)| (*start + line.closest_index_for_x(x)).min(self.end(*start)))
    }
}
impl Focusable for Multiline {
    fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() }
}
impl EntityInputHandler for Multiline {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r = self.range(r); *actual = Some(self.utf(&r)); Some(self.value[r].to_owned())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.utf(&self.selected), reversed: self.anchor == Some(self.selected.end) && !self.selected.is_empty() })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = self.range(r); self.anchor = None; self.reveal = true; cx.notify();
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { Some(self.value.encode_utf16().count()) }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> { self.marked.as_ref().map(|r| self.utf(r)) }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) { self.marked = None; self.lines.clear(); self.reveal = true; cx.notify(); }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.range(r)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        let end = r.start + text.len(); self.value.replace_range(r, text); self.lines.clear(); self.selected = end..end; self.anchor = None; self.marked = None; self.lines.clear(); self.reveal = true; cx.notify();
    }
    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, selection: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.range(r)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        let start = r.start; let units = self.units(start); self.value.replace_range(r, text); self.lines.clear();
        self.marked = (!text.is_empty()).then_some(start..start + text.len());
        self.selected = selection.map(|s| self.range(units + s.start..units + s.end)).unwrap_or(start + text.len()..start + text.len()); self.reveal = true; cx.notify();
    }

    fn bounds_for_range(&mut self, r: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let b = self.bounds?; let r = self.range(r);
        let (i, x) = self.locate(r.start)?; let (j, y) = self.locate(r.end)?;
        let top = b.top() + self.line_height * i as f32 - self.scroll;
        let bottom = b.top() + self.line_height * (j + 1) as f32 - self.scroll;
        let left = if i == j { b.left() + x - self.horizontal } else { b.left() };
        let right = b.left() + y - self.horizontal;
        Some(Bounds::from_corners(point(left.min(right), top), point(left.max(right), bottom)))
    }
    fn selection_bounds_for_range(&mut self, r: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Vec<Bounds<Pixels>> {
        let Some(b) = self.bounds else { return vec![] };
        let r = self.range(r);
        let Some((i, _)) = self.locate(r.start) else { return vec![] };
        let Some((j, _)) = self.locate(r.end) else { return vec![] };
        (i..=j).map(|k| {
            let (start, line) = &self.lines[k];
            let a = if k == i { line.x_for_index(r.start - *start) } else { px(0.) };
            let z = if k == j { line.x_for_index(r.end - *start) } else { line.x_for_index(self.end(*start) - *start) + px(5.) };
            let y = b.top() + self.line_height * k as f32 - self.scroll;
            Bounds::from_corners(point(b.left() + a - self.horizontal, y), point(b.left() + z - self.horizontal, y + self.line_height))
        }).collect()
    }
    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        self.bounds?; Some(self.units(self.at_point(p)))
    }
}
pub struct MultilineArea(pub Entity<Multiline>);
impl Element for MultilineArea {
    type RequestLayoutState = ();
    type PrepaintState = Vec<(usize, ShapedLine)>;
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static Location<'static>> { None }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default(); style.size.width = relative(1.).into(); style.size.height = px(120.).into();
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Self::PrepaintState {
        let input = self.0.read(cx); let style = window.text_style();
        let mut start = 0;
        input.value.split('\n').map(|part| {
            let text: gpui::SharedString = part.into();
            let run = TextRun { len: text.len(), font: style.font(), color: style.color, background_color: None, underline: None, strikethrough: None };
            let line = window.text_system().shape_line(text, style.font_size.to_pixels(window.rem_size()), &[run], None);
            let item = (start, line); start += part.len() + 1; item
        }).collect()
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), lines: &mut Self::PrepaintState, window: &mut Window, cx: &mut App) {
        let input = self.0.read(cx); let focus = input.focus.clone();
        let height = px(20.); let active = input.active();
        let index = lines.iter().rposition(|(s, _)| *s <= active).unwrap_or(0);
        let cursor_x = lines[index].1.x_for_index(active - lines[index].0);
        let mut scroll = input.scroll; let mut horizontal = input.horizontal;
        let max_scroll = (height * lines.len() as f32 - bounds.size.height).max(px(0.));
        scroll = scroll.min(max_scroll).max(px(0.));
        if input.reveal {
            let y = height * index as f32;
            if y < scroll { scroll = y; }
            if y + height > scroll + bounds.size.height { scroll = y + height - bounds.size.height; }
            if cursor_x < horizontal { horizontal = cursor_x; }
            if cursor_x + px(2.) > horizontal + bounds.size.width { horizontal = cursor_x + px(2.) - bounds.size.width; }
            horizontal = horizontal.max(px(0.));
        }
        let selected = input.selected.clone();
        let value_len = input.value.len();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for (i, (start, line)) in lines.iter().enumerate() {
                let y = bounds.top() + height * i as f32 - scroll;
                if y + height < bounds.top() || y > bounds.bottom() { continue; }
                let x = bounds.left() - horizontal;
                let end = lines.get(i + 1).map_or(value_len, |(next, _)| next - 1);
                let a = selected.start.max(*start); let z = selected.end.min(end);
                if focus.is_focused(window) && !selected.is_empty() && a <= z && selected.start <= end && selected.end > *start {
                    let left = line.x_for_index(a - *start);
                    let right = if selected.end > end { line.x_for_index(end - *start) + px(5.) } else { line.x_for_index(z - *start) };
                    window.paint_quad(fill(Bounds::from_corners(point(x + left, y), point(x + right, y + height)), rgb(0x9abcf1)));
                }
                line.paint(point(x, y), height, TextAlign::Left, None, window, cx).ok();
                if focus.is_focused(window) && i == index {
                    window.paint_quad(fill(Bounds::from_corners(point(x + cursor_x, y), point(x + cursor_x + px(1.), y + height)), rgb(0x3978db)));
                }
            }
        });
        let lines = std::mem::take(lines);
        self.0.update(cx, |input, _| {
            input.lines = lines; input.bounds = Some(bounds); input.line_height = height;
            input.scroll = scroll; input.horizontal = horizontal; input.reveal = false;
        });
    }
}
impl Render for Multiline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().id(("multiline", cx.entity_id())).key_context("Multiline").track_focus(&self.focus)
            .px(px(7.)).py(px(4.)).child(MultilineArea(cx.entity()))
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
            .on_action(cx.listener(|this, _: &Up, _, cx| { this.move_to(this.vertical(false)); cx.notify(); }))
            .on_action(cx.listener(|this, _: &Down, _, cx| { this.move_to(this.vertical(true)); cx.notify(); }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| { this.selected = 0..this.value.len(); this.anchor = Some(0); this.reveal = true; cx.notify(); }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &Cut, _, cx| {
                if !this.selected.is_empty() { this.copy(cx); this.erase(false, cx); }
            }))
            .on_action(cx.listener(|this, _: &Home, _, cx| { this.move_to(this.home(this.active())); cx.notify(); }))
            .on_action(cx.listener(|this, _: &End, _, cx| { this.move_to(this.end(this.active())); cx.notify(); }))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| { this.extend(this.previous(this.active())); cx.notify(); }))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| { this.extend(this.next(this.active())); cx.notify(); }))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| { this.extend(this.vertical(false)); cx.notify(); }))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| { this.extend(this.vertical(true)); cx.notify(); }))
            .on_action(cx.listener(|this, _: &SelectHome, _, cx| { this.extend(this.home(this.active())); cx.notify(); }))
            .on_action(cx.listener(|this, _: &SelectEnd, _, cx| { this.extend(this.end(this.active())); cx.notify(); }))
            .on_action(cx.listener(|this, _: &Newline, window, cx| this.replace_text_in_range(None, "\n", window, cx)))
            .on_action(cx.listener(|this, _: &Paste, window, cx| {
                if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    this.replace_text_in_range(None, &t.replace("\r\n", "\n").replace('\r', "\n"), window, cx);
                }
            }))
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                let delta = event.delta.pixel_delta(this.line_height);
                let max = (this.line_height * this.value.split('\n').count() as f32 - px(120.)).max(px(0.));
                this.scroll = (this.scroll - delta.y).max(px(0.)).min(max);
                this.horizontal = (this.horizontal - delta.x).max(px(0.));
                this.reveal = false; cx.notify();
            }))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                let n = this.at_point(event.position);
                if event.modifiers.shift { this.extend(n); } else { this.move_to(n); this.anchor = Some(n); }
                this.dragging = true; cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.dragging && event.dragging() { this.extend(this.at_point(event.position)); cx.notify(); }
                else { this.dragging = false; }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, _| { this.dragging = false; }))
            .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(|this, _, _, _| { this.dragging = false; }))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf16_boundaries_preserve_unicode() {
        assert_eq!(byte_at_utf16("中😀文", 1), 3);
        assert_eq!(byte_at_utf16("中😀文", 2), 3);
        assert_eq!(byte_at_utf16("中😀文", 3), 7);
    }
}
