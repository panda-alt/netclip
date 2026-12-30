use gpui::{Bounds, Pixels, point, px, size, rgb, fill};

#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub top: f32,
    pub height: f32,
    pub thumb: f32,
    pub travel: f32,
    pub max: f32,
}
impl Geometry {
    pub fn new(top: f32, height: f32, max: f32) -> Option<Self> {
        if height <= 0. || max <= 0. { return None; }
        let thumb = (height * height / (height + max)).max(24.).min(height);
        Some(Self { top, height, thumb, travel: height - thumb, max })
    }
    pub fn thumb_top(self, offset: f32) -> f32 {
        self.top + (-offset / self.max).clamp(0., 1.) * self.travel
    }
    pub fn offset_at(self, pointer: f32, grab: f32) -> f32 {
        if self.travel <= 0. { return 0.; }
        -((pointer - self.top - grab) / self.travel).clamp(0., 1.) * self.max
    }
    pub fn from_handle(handle: &gpui::ScrollHandle) -> Option<Self> {
        let bounds = handle.bounds();
        Self::new(bounds.top().into(), bounds.size.height.into(), handle.max_offset().y.into())
    }
}
pub fn set_offset(handle: &gpui::ScrollHandle, y: f32) {
    handle.set_offset(point(handle.offset().x, px(y)));
}
pub fn paint(bounds: Bounds<Pixels>, handle: &gpui::ScrollHandle, dark: bool, scale: f32, window: &mut gpui::Window) {
    let Some(g) = Geometry::from_handle(handle) else { return };
    let width = (6. * scale).min(f32::from(bounds.size.width));
    let x = f32::from(bounds.left()) + (f32::from(bounds.size.width) - width) / 2.;
    let track = Bounds::new(point(px(x), px(g.top)), size(px(width), px(g.height)));
    let thumb = Bounds::new(point(px(x), px(g.thumb_top(handle.offset().y.into()))), size(px(width), px(g.thumb)));
    window.paint_quad(fill(track, rgb(if dark { 0x343e4d } else { 0xdce3ed })).corner_radii(px(width / 2.)));
    window.paint_quad(fill(thumb, rgb(if dark { 0x899bb3 } else { 0x71839b })).corner_radii(px(width / 2.)));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn proportional_and_clamped() {
        let g = Geometry::new(10., 100., 100.).unwrap();
        assert_eq!(g.thumb, 50.);
        assert_eq!(g.thumb_top(-50.), 35.);
        assert_eq!(g.offset_at(60., 25.), -50.);
        assert_eq!(g.offset_at(999., 25.), -100.);
        assert!(Geometry::new(0., 100., 0.).is_none());
    }
    #[test] fn minimum_thumb_and_small_viewport() {
        let g = Geometry::new(0., 10., 1000.).unwrap();
        assert_eq!(g.travel, 0.);
        assert_eq!(g.offset_at(5., 0.), 0.);
    }
}
