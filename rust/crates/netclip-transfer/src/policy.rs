use netclip_core::config::ClipboardConfig;
use regex::Regex;
use std::io;
#[derive(Clone, Debug)]
pub struct Blob {
    pub name: String,
    pub data: Vec<u8>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Text,
    Html,
    Rtf,
    Image,
    Ole,
    Other,
}
pub fn category(name: &str) -> Category {
    let n = name.to_ascii_lowercase();
    match n.as_str() {
        "cf_unicodetext" | "cf_text" | "cf_oemtext" => Category::Text,
        "html format" | "html" => Category::Html,
        "rich text format" | "rtf" => Category::Rtf,
        "cf_dib"
        | "cf_dibv5"
        | "cf_metafilepict"
        | "cf_enhmetafile"
        | "cf_tiff"
        | "png"
        | "image/png"
        | "image/bmp"
        | "image/tiff"
        | "image/jpeg"
        | "image/gif"
        | "jfif"
        | "gif"
        | "deviceindependentbitmap" => Category::Image,
        _ if n.contains("powerpoint") || n.contains("pbrush") => Category::Image,
        _ if n.contains("mathtype")
            || n.contains("equation")
            || n.contains("ole")
            || n == "native" =>
        {
            Category::Ole
        }
        _ => Category::Other,
    }
}
pub fn forbidden(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        "cf_hdrop"
            | "filedrop"
            | "cf_bitmap"
            | "cf_palette"
            | "cf_localе"
            | "cf_locale"
            | "shell idlist array"
            | "shell object offsets"
            | "shell objects offsets"
            | "filename"
            | "filenamew"
            | "filegroupdescriptor"
            | "filegroupdescriptorw"
            | "filecontents"
            | "asyncflag"
            | "dropdescription"
            | "dataobjectattributes"
            | "dataobjectattributesrequiringelevation"
            | "inshelldragloop"
            | "untrusteddragdrop"
            | "preferred dropeffect"
            | "performed dropeffect"
            | "logical performed dropeffect"
            | "paste succeeded"
    )
}
pub fn sensitive_process(process: &str) -> bool {
    matches!(
        process.to_ascii_lowercase().as_str(),
        "keepass.exe"
            | "keepassxc.exe"
            | "keepass2.exe"
            | "1password.exe"
            | "bitwarden.exe"
            | "enpass.exe"
            | "dashlane.exe"
            | "protonpass.exe"
            | "proton pass.exe"
            | "lastpass.exe"
            | "keepassxc-cli.exe"
    )
}
pub struct Policy {
    pub config: ClipboardConfig,
    exclude: Vec<Regex>,
    private: Vec<Regex>,
    rules: Vec<(String, Vec<Regex>)>,
}
impl Policy {
    pub fn new(config: ClipboardConfig) -> io::Result<Self> {
        let compile = |v: &[String]| {
            v.iter()
                .map(|s| Regex::new(s).map_err(io::Error::other))
                .collect::<io::Result<Vec<_>>>()
        };
        let exclude = compile(&config.formats.exclude)?;
        let private = compile(&config.formats.allow_private)?;
        let rules = config
            .formats
            .exclude_by_process
            .iter()
            .map(|r| Ok((r.process.to_ascii_lowercase(), compile(&r.exclude)?)))
            .collect::<io::Result<_>>()?;
        Ok(Self {
            config,
            exclude,
            private,
            rules,
        })
    }
    pub fn files_allowed(&self, process: &str) -> bool {
        if !self.config.enable || !self.config.sync_files || sensitive_process(process) {
            return false;
        }
        let patterns = self
            .rules
            .iter()
            .find(|(p, _)| p == &process.to_ascii_lowercase())
            .map(|(_, r)| r)
            .unwrap_or(&self.exclude);
        !patterns.iter().any(|p| p.is_match("CF_HDROP"))
    }
    pub fn allowed(&self, name: &str, process: &str) -> bool {
        if !self.config.enable
            || sensitive_process(process)
            || forbidden(name)
            || name.len() > 256
            || name.contains('\0')
        {
            return false;
        }
        let cat = category(name);
        let enabled = match cat {
            Category::Text => self.config.sync_text,
            Category::Html => self.config.sync_html,
            Category::Rtf => self.config.sync_rtf,
            Category::Image => self.config.sync_image,
            Category::Ole | Category::Other => self.config.formats.forward_all,
        };
        if !enabled {
            return false;
        }
        let patterns = self
            .rules
            .iter()
            .find(|(p, _)| p == &process.to_ascii_lowercase())
            .map(|(_, r)| r)
            .unwrap_or(&self.exclude);
        if patterns.iter().any(|p| p.is_match(name)) {
            return false;
        }
        if matches!(cat, Category::Ole | Category::Other)
            && !self.private.is_empty()
            && !self.private.iter().any(|p| p.is_match(name))
        {
            return false;
        }
        true
    }
    pub fn order(&self, blobs: &mut Vec<Blob>) {
        // Discard lower fidelity equivalents only after a successful read.
        for group in [
            &["CF_UNICODETEXT", "CF_TEXT", "CF_OEMTEXT"][..],
            &["CF_DIBV5", "CF_DIB"][..],
            &["CF_ENHMETAFILE", "CF_METAFILEPICT"][..],
        ] {
            if let Some(best) = group
                .iter()
                .copied()
                .find(|n| blobs.iter().any(|b| b.name == *n))
            {
                blobs.retain(|b| !group.contains(&b.name.as_str()) || b.name == best);
            }
        }
        blobs.sort_by_key(|b| {
            self.config
                .formats
                .paste_priority
                .iter()
                .position(|n| n == &b.name)
                .unwrap_or(usize::MAX)
        });
    }
    pub fn max_format(&self) -> usize {
        mb(self.config.formats.per_format_max_mb)
    }
    pub fn max_payload(&self) -> usize {
        mb(self.config.max_payload_mb)
    }
}
fn mb(n: u64) -> usize {
    n.saturating_mul(1024 * 1024).min(512 * 1024 * 1024) as usize
}
#[cfg(test)]
mod tests {
    use super::*;
    use netclip_core::config::ProcessRule;
    #[test]
    fn rules_and_private_formats() {
        let mut c = ClipboardConfig::default();
        c.formats.exclude = vec!["Math".into()];
        c.formats.exclude_by_process = vec![ProcessRule {
            process: "ppt.exe".into(),
            exclude: vec!["HTML".into()],
        }];
        let p = Policy::new(c).unwrap();
        assert!(!p.allowed("MathType 5.0 Equations", "other"));
        assert!(p.allowed("MathType 5.0 Equations", "PPT.EXE"));
        assert!(!p.allowed("HTML Format", "ppt.exe"));
        assert!(!p.allowed("Shell IDList Array", ""));
        assert!(p.allowed("CF_UNICODETEXT", ""));
    }
    #[test]
    fn wmf_fallback_is_allowed_when_emf_is_unavailable() {
        let p = Policy::new(ClipboardConfig::default()).unwrap();
        assert!(p.allowed("CF_METAFILEPICT", ""));
        let mut only = vec![Blob {
            name: "CF_METAFILEPICT".into(),
            data: vec![1],
        }];
        p.order(&mut only);
        assert_eq!(only[0].name, "CF_METAFILEPICT");
        only.push(Blob {
            name: "CF_ENHMETAFILE".into(),
            data: vec![2],
        });
        p.order(&mut only);
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].name, "CF_ENHMETAFILE");
        let mut cfg = ClipboardConfig::default();
        cfg.sync_image = false;
        assert!(!Policy::new(cfg).unwrap().allowed("CF_METAFILEPICT", ""));
    }
    #[test]
    fn password_managers_are_excluded() {
        let p = Policy::new(ClipboardConfig::default()).unwrap();
        assert!(!p.allowed("CF_UNICODETEXT", "KeePassXC.exe"));
        assert!(!p.files_allowed("1Password.exe"));
    }
    #[test]
    fn fidelity() {
        let p = Policy::new(ClipboardConfig::default()).unwrap();
        let mut b = ["CF_TEXT", "CF_UNICODETEXT", "CF_DIB", "CF_DIBV5"]
            .map(|n| Blob {
                name: n.into(),
                data: vec![1],
            })
            .to_vec();
        p.order(&mut b);
        assert_eq!(b.len(), 2);
    }
}
