use regex::bytes::Regex;
use std::{fs::File, io::Read, path::Path};
const MAX_IMAGE: u64 = 8 * 1024 * 1024;
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for b in data.chunks(3) {
        let n = ((b[0] as u32) << 16)
            | ((b.get(1).copied().unwrap_or(0) as u32) << 8)
            | b.get(2).copied().unwrap_or(0) as u32;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if b.len() > 1 {
            T[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if b.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
fn unescape(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1
        }
    }
    String::from_utf8(out).ok()
}
pub fn inline(data: &[u8], limit: usize) -> Vec<u8> {
    let re = Regex::new(r#"(?i)(src|href)\s*=\s*["']file:///([^"']+)["']"#).unwrap();
    let mut out = vec![];
    let mut last = 0;
    for c in re.captures_iter(data) {
        let m = c.get(0).unwrap();
        let raw = std::str::from_utf8(&c[2]).ok().and_then(unescape);
        let Some(path) = raw else { continue };
        // Only local drive paths. Never follow UNC paths from clipboard HTML.
        let bytes = path.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || bytes[2] != b'/'
        {
            continue;
        }
        let p = Path::new(&path);
        let mime = match p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            "svg" => "image/svg+xml",
            "webp" => "image/webp",
            _ => continue,
        };
        let Ok(meta) = p.metadata() else { continue };
        if !meta.is_file() || meta.len() > MAX_IMAGE {
            continue;
        }
        let Ok(f) = File::open(p) else { continue };
        let mut bytes = vec![];
        if f.take(MAX_IMAGE + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_IMAGE
        {
            continue;
        }
        let encoded = base64(&bytes);
        let replacement = format!(
            "{}=\"data:{mime};base64,{encoded}\"",
            String::from_utf8_lossy(&c[1])
        );
        if out
            .len()
            .saturating_add(m.start() - last)
            .saturating_add(replacement.len())
            .saturating_add(data.len() - m.end())
            > limit
        {
            continue;
        }
        out.extend_from_slice(&data[last..m.start()]);
        out.extend_from_slice(replacement.as_bytes());
        last = m.end();
    }
    if last == 0 {
        return data.to_vec();
    }
    out.extend_from_slice(&data[last..]);
    fix_offsets(&mut out);
    out
}
fn fix_offsets(data: &mut [u8]) {
    if !data.starts_with(b"Version:") {
        return;
    }
    let re = Regex::new(r"(EndHTML|StartFragment|EndFragment|StartSelection|EndSelection):(\d+)")
        .unwrap();
    let find = |needle: &[u8]| data.windows(needle.len()).position(|w| w == needle);
    let values = [
        ("EndHTML", Some(data.len())),
        (
            "StartFragment",
            find(b"<!--StartFragment-->").map(|n| n + 20),
        ),
        ("EndFragment", find(b"<!--EndFragment-->")),
        (
            "StartSelection",
            find(b"<!--StartSelection-->").map(|n| n + 21),
        ),
        ("EndSelection", find(b"<!--EndSelection-->")),
    ];
    let edits: Vec<_> = re
        .captures_iter(data)
        .filter_map(|c| {
            let name = std::str::from_utf8(&c[1]).ok()?;
            let val = values.iter().find(|(n, _)| *n == name)?.1?;
            let m = c.get(2)?;
            let s = format!("{val:0width$}", width = m.len());
            (s.len() == m.len()).then_some((m.start(), m.end(), s))
        })
        .collect();
    for (a, b, s) in edits {
        data[a..b].copy_from_slice(s.as_bytes())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offsets() {
        let mut b=b"Version:1.0\nEndHTML:0000000000\nStartFragment:0000000000\n<!--StartFragment-->abc<!--EndFragment-->".to_vec();
        fix_offsets(&mut b);
        assert!(
            String::from_utf8(b.clone())
                .unwrap()
                .contains(&format!("EndHTML:{:010}", b.len()))
        );
    }
    #[test]
    fn encoding() {
        assert_eq!(base64(b"abcde"), "YWJjZGU=");
        assert_eq!(unescape("C:/a%20b"), Some("C:/a b".into()));
    }
}
