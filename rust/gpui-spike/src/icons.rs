use std::borrow::Cow;
use gpui::{AssetSource, SharedString};
pub struct Icons;
pub const PATHS: [&str; 8] = ["activity", "network", "layout-grid", "keyboard", "clipboard", "settings", "shield", "code"];
impl AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = match path {
            "activity" => include_bytes!("../assets/lucide/activity.svg"),
            "network" => include_bytes!("../assets/lucide/network.svg"),
            "layout-grid" => include_bytes!("../assets/lucide/layout-grid.svg"),
            "keyboard" => include_bytes!("../assets/lucide/keyboard.svg"),
            "clipboard" => include_bytes!("../assets/lucide/clipboard.svg"),
            "settings" => include_bytes!("../assets/lucide/settings.svg"),
            "shield" => include_bytes!("../assets/lucide/shield.svg"),
            "code" => include_bytes!("../assets/lucide/code.svg"),
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }
    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(PATHS.iter().map(|s| (*s).into()).collect())
    }
}
