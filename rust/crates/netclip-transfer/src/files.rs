use netclip_core::protocol::{FileItem, FileReceiverState, Frame, Message, hex};
use rand::Rng;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::UNIX_EPOCH,
};
pub const MAX_FILES: usize = 4096;
fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}
pub fn id() -> String {
    format!("{:032x}", rand::thread_rng().r#gen::<u128>())
}
pub fn valid_name(s: &str) -> bool {
    if s.is_empty()
        || s.len() > 240
        || s == "."
        || s == ".."
        || s.ends_with([' ', '.'])
        || s.chars().any(|c| c < ' ' || "<>:\"/\\|?*".contains(c))
    {
        return false;
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !(stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}
fn valid_rel(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && s.split('/').count() <= 64 && s.split('/').all(valid_name)
}
fn reparse(m: &fs::Metadata) -> bool {
    m.file_attributes() & 0x400 != 0 || m.file_type().is_symlink()
}
/// Check each existing ancestor before creating any new directory.
fn safe_root(root: &Path) -> io::Result<PathBuf> {
    let absolute = if root.is_absolute() {
        root.to_owned()
    } else {
        std::env::current_dir()?.join(root)
    };
    let mut current = PathBuf::new();
    for c in absolute.components() {
        match c {
            Component::ParentDir => return Err(invalid("接收目录包含上级路径")),
            Component::CurDir => continue,
            _ => current.push(c.as_os_str()),
        }
        if let Ok(m) = fs::symlink_metadata(&current) {
            if reparse(&m) || !m.is_dir() {
                return Err(invalid("接收目录包含重解析点或非目录"));
            }
        } else if current.parent().is_some() {
            fs::create_dir(&current)?;
            let m = fs::symlink_metadata(&current)?;
            if reparse(&m) || !m.is_dir() {
                return Err(invalid("接收目录无效"));
            }
        }
    }
    Ok(current)
}
fn digest(
    path: &Path,
    generation: u64,
    epoch: &AtomicU64,
    cancel: &AtomicBool,
) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        if epoch.load(Ordering::Acquire) != generation || cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}
fn visit(
    p: &Path,
    rel: String,
    g: u64,
    epoch: &AtomicU64,
    cancel: &AtomicBool,
    items: &mut Vec<FileItem>,
    paths: &mut Vec<PathBuf>,
) -> io::Result<()> {
    if epoch.load(Ordering::Acquire) != g || cancel.load(Ordering::Acquire) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    if items.len() >= MAX_FILES || !valid_rel(&rel) {
        return Err(invalid("目录层级、文件名或数量超限"));
    }
    let meta = fs::symlink_metadata(p)?;
    if reparse(&meta) {
        return Err(invalid("拒绝发送符号链接或重解析点"));
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(invalid("不支持的文件类型"));
    }
    let name = rel.rsplit('/').next().unwrap().to_owned();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    let is_dir = meta.is_dir();
    let sha256 = if is_dir {
        None
    } else {
        Some(digest(p, g, epoch, cancel)?)
    };
    items.push(FileItem {
        name,
        rel: rel.clone(),
        size: if is_dir { 0 } else { meta.len() },
        mtime,
        sha256,
        is_dir,
    });
    paths.push(p.to_owned());
    if is_dir {
        let mut entries = fs::read_dir(p)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| invalid("文件名不是有效 Unicode"))?;
            visit(
                &e.path(),
                format!("{rel}/{name}"),
                g,
                epoch,
                cancel,
                items,
                paths,
            )?;
        }
    }
    Ok(())
}
pub struct Sender {
    pub id: String,
    pub items: Vec<FileItem>,
    paths: Vec<PathBuf>,
    skip: Option<Vec<usize>>,
    index: usize,
    offset: u64,
    file: Option<File>,
    hash: Sha256,
    chunk: usize,
    sent: u64,
}
impl Sender {
    #[cfg(test)]
    pub fn plan(
        paths: &[PathBuf],
        generation: u64,
        epoch: &AtomicU64,
        chunk: usize,
    ) -> io::Result<Option<Self>> {
        Self::plan_cancellable(paths, generation, epoch, chunk, &AtomicBool::new(false))
    }
    pub fn plan_cancellable(
        paths: &[PathBuf],
        generation: u64,
        epoch: &AtomicU64,
        chunk: usize,
        cancel: &AtomicBool,
    ) -> io::Result<Option<Self>> {
        let mut items = vec![];
        let mut local = vec![];
        for p in paths {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| invalid("无效源路径"))?;
            visit(
                p,
                name.into(),
                generation,
                epoch,
                cancel,
                &mut items,
                &mut local,
            )?;
        }
        if items.is_empty() {
            return Ok(None);
        }
        let mut names = HashSet::new();
        if items
            .iter()
            .any(|i| !names.insert(i.rel.to_ascii_lowercase()))
        {
            return Err(invalid("源路径名称冲突"));
        }
        Ok(Some(Self {
            id: id(),
            items,
            paths: local,
            skip: None,
            index: 0,
            offset: 0,
            file: None,
            hash: Sha256::new(),
            chunk: chunk.clamp(1024, 16 * 1024 * 1024),
            sent: 0,
        }))
    }
    pub fn transferred(&self) -> u64 {
        self.sent
    }
    pub fn bytes(&self) -> u64 {
        self.items
            .iter()
            .fold(0u64, |a, f| a.saturating_add(f.size))
    }
    pub fn begin(&self) -> Frame {
        Frame {
            message: Message::FileBegin {
                id: self.id.clone(),
                files: self.items.clone(),
            },
            blob: vec![],
        }
    }
    pub fn ack(&mut self, skip: Vec<usize>) -> io::Result<()> {
        if self.skip.is_some() || skip.iter().any(|i| *i >= self.items.len()) {
            return Err(invalid("无效跳过索引"));
        }
        self.skip = Some(skip);
        Ok(())
    }
    pub fn step(&mut self) -> io::Result<Option<Frame>> {
        let Some(skip) = &self.skip else {
            return Ok(None);
        };
        while self.index < self.items.len()
            && (self.items[self.index].is_dir || skip.contains(&self.index))
        {
            self.index += 1
        }
        if self.index == self.items.len() {
            self.index += 1;
            return Ok(Some(Frame {
                message: Message::FileDone {
                    id: self.id.clone(),
                },
                blob: vec![],
            }));
        }
        if self.index > self.items.len() {
            return Ok(None);
        }
        if self.file.is_none() {
            let meta = fs::symlink_metadata(&self.paths[self.index])?;
            if reparse(&meta) || !meta.is_file() {
                return Err(invalid("源文件类型已变化"));
            }
            self.file = Some(File::open(&self.paths[self.index])?);
        }
        let remaining = self.items[self.index].size - self.offset;
        if remaining > 0 {
            let mut data = vec![0; self.chunk.min(remaining as usize)];
            self.file.as_mut().unwrap().read_exact(&mut data)?;
            self.hash.update(&data);
            let frame = Frame {
                message: Message::FileChunk {
                    id: self.id.clone(),
                    index: self.index,
                    offset: self.offset,
                },
                blob: data,
            };
            self.offset += frame.blob.len() as u64;
            self.sent += frame.blob.len() as u64;
            return Ok(Some(frame));
        }
        let hash = hex(&self.hash.clone().finalize());
        if self.items[self.index].sha256.as_deref() != Some(&hash) {
            return Err(invalid("发送期间文件内容发生变化"));
        }
        let frame = Frame {
            message: Message::FileEnd {
                id: self.id.clone(),
                index: self.index,
                sha256: hash,
            },
            blob: vec![],
        };
        self.index += 1;
        self.offset = 0;
        self.file = None;
        self.hash = Sha256::new();
        Ok(Some(frame))
    }
    pub fn done(&self) -> bool {
        self.index > self.items.len()
    }
}
struct Part {
    path: PathBuf,
    file: Option<File>,
    check: Option<FileReceiverState>,
    complete: bool,
}
pub struct Receiver {
    dir: PathBuf,
    final_dir: PathBuf,
    parts: Vec<Part>,
    items: Vec<FileItem>,
    finished: bool,
    keep_marker: bool,
    marker_lock: Option<File>,
}
impl Receiver {
    pub fn begin(
        _id: String,
        items: Vec<FileItem>,
        root: &Path,
        cache: &HashMap<String, PathBuf>,
    ) -> io::Result<(Self, Vec<usize>)> {
        if items.is_empty() || items.len() > MAX_FILES {
            return Err(invalid("文件清单数量无效"));
        }
        let mut seen = HashMap::<String, bool>::new();
        for f in &items {
            if f.rel
                .split("/")
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case(".netclip-owner"))
                || !valid_rel(&f.rel)
                || f.rel.rsplit('/').next() != Some(f.name.as_str())
                || (f.is_dir && (f.size != 0 || f.sha256.is_some()))
                || (!f.is_dir
                    && f.sha256
                        .as_ref()
                        .is_none_or(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit())))
            {
                return Err(invalid("文件清单路径或摘要无效"));
            }
            if let Some((parent, _)) = f.rel.rsplit_once('/') {
                if seen.get(&parent.to_ascii_lowercase()) != Some(&true) {
                    return Err(invalid("父目录未声明"));
                }
            }
            if seen.insert(f.rel.to_ascii_lowercase(), f.is_dir).is_some() {
                return Err(invalid("重复路径"));
            }
        }
        let root = safe_root(root)?;
        let token = id();
        let dir = root.join(format!(".netclip-{token}.partial"));
        let final_dir = root.join(format!("netclip-{token}"));
        fs::create_dir(&dir)?;
        if let Err(e) = fs::write(dir.join(".netclip-owner"), b"netclip-stage-v1") {
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
        let marker_lock = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.join(".netclip-owner"))?;
        let mut out = Self {
            dir,
            final_dir,
            parts: vec![],
            items,
            finished: false,
            keep_marker: false,
            marker_lock: Some(marker_lock),
        };
        let mut skip = vec![];
        for (i, item) in out.items.iter().enumerate() {
            let mut path = out.dir.clone();
            for component in item.rel.split('/') {
                path.push(component)
            }
            if item.is_dir {
                fs::create_dir(&path)?;
                out.parts.push(Part {
                    path,
                    file: None,
                    check: None,
                    complete: true,
                });
                continue;
            }
            let mut reused = false;
            if let Some(hash) = &item.sha256 {
                if let Some(old) = cache.get(hash) {
                    if fs::symlink_metadata(old)
                        .is_ok_and(|m| m.is_file() && !reparse(&m) && m.len() == item.size)
                        && fs::copy(old, &path).is_ok()
                    {
                        let actual = sha_file(&path)?;
                        if actual.eq_ignore_ascii_case(hash) {
                            reused = true;
                            skip.push(i)
                        } else {
                            fs::remove_file(&path)?;
                        }
                    }
                }
            }
            let file = if reused {
                None
            } else {
                Some(
                    OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&path)?,
                )
            };
            out.parts.push(Part {
                path,
                file,
                check: if reused {
                    None
                } else {
                    Some(FileReceiverState::new(item.size))
                },
                complete: reused,
            });
        }
        Ok((out, skip))
    }
    pub fn chunk(&mut self, index: usize, offset: u64, data: &[u8]) -> io::Result<()> {
        let p = self
            .parts
            .get_mut(index)
            .ok_or_else(|| invalid("文件索引无效"))?;
        if data.len() > 16 * 1024 * 1024 {
            return Err(invalid("文件块过大"));
        }
        p.check
            .as_mut()
            .ok_or_else(|| invalid("文件已完成"))?
            .chunk(offset, data)
            .map_err(io::Error::other)?;
        p.file
            .as_mut()
            .ok_or_else(|| invalid("文件未打开"))?
            .write_all(data)
    }
    pub fn end(&mut self, index: usize, hash: &str) -> io::Result<()> {
        let p = self
            .parts
            .get_mut(index)
            .ok_or_else(|| invalid("文件索引无效"))?;
        if self.items[index]
            .sha256
            .as_ref()
            .is_some_and(|s| !s.eq_ignore_ascii_case(hash))
        {
            return Err(invalid("清单摘要不匹配"));
        }
        let check = p.check.take().ok_or_else(|| invalid("重复结束"))?;
        check.finish(hash).map_err(io::Error::other)?;
        if let Some(mut file) = p.file.take() {
            file.flush()?;
        }
        p.complete = true;
        Ok(())
    }
    pub fn keep_for_cleanup(&mut self) {
        self.keep_marker = true
    }
    pub fn finish(mut self) -> io::Result<(Vec<(String, PathBuf)>, Vec<PathBuf>)> {
        if self.parts.iter().any(|p| !p.complete) {
            return Err(invalid("文件未完整接收"));
        }
        if self.final_dir.exists() {
            return Err(invalid("交付目录已存在"));
        }
        self.marker_lock.take();
        if self.keep_marker {
            fs::write(self.dir.join(".netclip-owner"), b"netclip-stage-v1")?;
        }
        if !self.keep_marker {
            fs::remove_file(self.dir.join(".netclip-owner"))?;
        }
        fs::rename(&self.dir, &self.final_dir)?;
        let paths = self
            .parts
            .iter()
            .zip(&self.items)
            .filter(|(_, i)| !i.is_dir)
            .map(|(p, i)| {
                let rel = p.path.strip_prefix(&self.dir).unwrap();
                (
                    i.sha256.clone().unwrap_or_default(),
                    self.final_dir.join(rel),
                )
            })
            .collect();
        let top = self
            .top_paths()
            .into_iter()
            .map(|p| self.final_dir.join(p))
            .collect();
        self.finished = true;
        Ok((paths, top))
    }
    pub fn top_paths(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|i| !i.rel.contains('/'))
            .map(|i| i.rel.clone())
            .collect()
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.marker_lock.take();
        self.parts.clear();
        if !self.finished {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}
/// Remove only marked NetClip staging directories older than the supplied TTL.
pub fn cleanup_staging(root: &Path, ttl: std::time::Duration) -> io::Result<usize> {
    if ttl.is_zero() || !root.exists() {
        return Ok(0);
    }
    let root = safe_root(root)?;
    let mut removed = 0;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let token = if let Some(t) = name.strip_prefix("netclip-") {
            t
        } else if let Some(t) = name
            .strip_prefix(".netclip-")
            .and_then(|s| s.strip_suffix(".partial"))
        {
            t
        } else {
            continue;
        };
        if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() || reparse(&meta) {
            continue;
        }
        let marker = path.join(".netclip-owner");
        let Ok(meta) = fs::symlink_metadata(&marker) else {
            continue;
        };
        if !meta.is_file() || reparse(&meta) || meta.len() != 16 {
            continue;
        }
        if fs::read(&marker).ok().as_deref() != Some(b"netclip-stage-v1") {
            continue;
        }
        let age = meta
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .unwrap_or_default();
        if age < ttl {
            continue;
        }
        if fs::remove_dir_all(&path).is_ok() {
            removed += 1
        }
    }
    Ok(removed)
}
fn sha_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut b = [0u8; 65536];
    loop {
        let n = f.read(&mut b)?;
        if n == 0 {
            break;
        }
        h.update(&b[..n]);
    }
    Ok(hex(&h.finalize()))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn item(rel: &str, data: &[u8], dir: bool) -> FileItem {
        FileItem {
            name: rel.rsplit('/').next().unwrap().into(),
            rel: rel.into(),
            size: data.len() as u64,
            mtime: None,
            sha256: if dir {
                None
            } else {
                Some(hex(&Sha256::digest(data)))
            },
            is_dir: dir,
        }
    }
    #[test]
    fn names() {
        for n in [
            "../a",
            "C:\\x",
            "CON.txt",
            "a:b",
            "x.",
            "..",
            "a/b",
            "\\\\server",
        ] {
            assert!(!valid_name(n), "{n}")
        }
        assert!(valid_name("资料.txt"));
    }
    #[test]
    fn strict_receive_and_cleanup() {
        let t = tempfile::tempdir().unwrap();
        let i = item("a", b"abc", false);
        let (mut r, _) = Receiver::begin("x".into(), vec![i], t.path(), &HashMap::new()).unwrap();
        assert!(r.chunk(0, 1, b"a").is_err());
        r.chunk(0, 0, b"abc").unwrap();
        let hash = hex(&Sha256::digest(b"abc"));
        r.end(0, &hash).unwrap();
        let paths = r.finish().unwrap();
        assert_eq!(fs::read(&paths.0[0].1).unwrap(), b"abc");
    }
    #[test]
    fn empty_directory_and_reuse() {
        let t = tempfile::tempdir().unwrap();
        let old = t.path().join("old");
        fs::write(&old, []).unwrap();
        let hash = hex(&Sha256::digest([]));
        let mut cache = HashMap::new();
        cache.insert(hash, old);
        let (r, skip) = Receiver::begin(
            "x".into(),
            vec![
                item("dir", b"", true),
                item("dir/empty", b"", true),
                item("dir/file", b"", false),
            ],
            t.path(),
            &cache,
        )
        .unwrap();
        assert_eq!(skip, vec![2]);
        let p = r.finish().unwrap();
        assert!(p.0[0].1.parent().unwrap().join("empty").is_dir());
    }
    #[test]
    fn rejects_escape_and_duplicate() {
        let t = tempfile::tempdir().unwrap();
        for rel in [
            "../x",
            "C:/x",
            "//server/x",
            "dir/a:b",
            "dir/../x",
            "dir/CON",
        ] {
            assert!(
                Receiver::begin(
                    "x".into(),
                    vec![item(rel, b"", false)],
                    t.path(),
                    &HashMap::new()
                )
                .is_err(),
                "{rel}"
            );
        }
        assert!(
            Receiver::begin(
                "x".into(),
                vec![item("A", b"", true), item("a", b"", true)],
                t.path(),
                &HashMap::new()
            )
            .is_err()
        );
    }
    #[test]
    fn sender_walks_tree() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("root");
        fs::create_dir_all(root.join("empty")).unwrap();
        fs::write(root.join("x"), b"a").unwrap();
        let s = Sender::plan(&[root], 0, &AtomicU64::new(0), 1024)
            .unwrap()
            .unwrap();
        assert_eq!(s.items.len(), 3);
        assert!(s.items.iter().any(|i| i.rel == "root/empty" && i.is_dir));
    }
}
