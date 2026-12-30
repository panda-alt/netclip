use crate::{
    clipboard,
    files::{self, Receiver, Sender},
    policy::{Blob, Policy, forbidden},
};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use netclip_core::{
    config::{ClipboardConfig, FileDelivery, ThresholdAction},
    protocol::{ClipFormat, FileItem, Frame, Message},
};
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Read, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
const CHUNK: usize = 256 * 1024;
#[derive(Debug, Clone)]
pub enum TransferEvent {
    DecisionRequired {
        id: String,
        name: String,
        bytes: u64,
    },
    Progress {
        id: String,
        bytes: u64,
        total: u64,
    },
    Delivered {
        id: String,
        paths: Vec<PathBuf>,
    },
    Cancelled {
        id: String,
        reason: String,
    },
    Error {
        reason: String,
    },
}
#[derive(Default)]
pub struct Output {
    pub frames: Vec<Frame>,
    pub events: Vec<TransferEvent>,
}
enum Op {
    Receive(Frame),
    Decide(String, bool),
    Cancel(String),
}
struct Command {
    generation: u64,
    op: Op,
}
struct ResultItem {
    generation: u64,
    frame: Option<Frame>,
    event: Option<TransferEvent>,
}
/// Nonblocking session facade. Clipboard, compression, hashing and disk I/O run on its worker.
pub struct Transfer {
    tx: mpsc::SyncSender<Command>,
    rx: mpsc::Receiver<ResultItem>,
    epoch: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
    generation: u64,
    frames: VecDeque<Frame>,
    events: VecDeque<TransferEvent>,
    decisions: HashMap<String, (String, u64)>,
}
impl Transfer {
    pub fn new(config: ClipboardConfig) -> io::Result<Self> {
        let policy = Policy::new(config)?;
        let (tx, commands) = mpsc::sync_channel(256);
        let (out, rx) = mpsc::sync_channel(32);
        let epoch = Arc::new(AtomicU64::new(0));
        let e = epoch.clone();
        let worker = thread::Builder::new()
            .name("netclip-transfer".into())
            .spawn(move || worker(policy, commands, out, e))?;
        Ok(Self {
            tx,
            rx,
            epoch,
            worker: Some(worker),
            generation: 0,
            frames: VecDeque::new(),
            events: VecDeque::new(),
            decisions: HashMap::new(),
        })
    }
    fn command(&self, op: Op) -> io::Result<()> {
        self.tx
            .try_send(Command {
                generation: self.generation,
                op,
            })
            .map_err(|e| io::Error::new(io::ErrorKind::WouldBlock, e.to_string()))
    }
    pub fn reset(&mut self, generation: u64) {
        self.generation = generation;
        self.epoch.store(generation, Ordering::Release);
        self.frames.clear();
        self.events.clear();
        self.decisions.clear();
        while self.rx.try_recv().is_ok() {}
    }
    fn drain(&mut self) {
        for _ in 0..32 {
            let Ok(v) = self.rx.try_recv() else { break };
            if v.generation != self.generation {
                continue;
            }
            if let Some(f) = v.frame {
                self.frames.push_back(f)
            }
            if let Some(e) = v.event {
                match &e {
                    TransferEvent::DecisionRequired { id, name, bytes } => {
                        self.decisions.insert(id.clone(), (name.clone(), *bytes));
                    }
                    TransferEvent::Cancelled { id, .. } | TransferEvent::Delivered { id, .. } => {
                        self.decisions.remove(id);
                    }
                    _ => (),
                }
                self.events.push_back(e)
            }
        }
    }
    pub fn poll_local(&mut self) -> io::Result<Output> {
        self.drain();
        Ok(Output {
            frames: self.frames.drain(..).collect(),
            events: self.events.drain(..).collect(),
        })
    }
    pub fn receive(&mut self, generation: u64, frame: Frame) -> io::Result<Output> {
        if generation != self.generation {
            return Ok(Output::default());
        }
        self.command(Op::Receive(frame))?;
        Ok(Output::default())
    }
    pub fn decide(&mut self, id: &str, allow: bool) -> io::Result<Output> {
        self.command(Op::Decide(id.into(), allow))?;
        self.decisions.remove(id);
        Ok(Output::default())
    }
    pub fn pending_decisions(&self) -> Vec<(String, String, u64)> {
        self.decisions
            .iter()
            .map(|(id, (name, bytes))| (id.clone(), name.clone(), *bytes))
            .collect()
    }
    pub fn cancel(&mut self, id: &str) -> io::Result<()> {
        self.command(Op::Cancel(id.into()))?;
        self.decisions.remove(id);
        Ok(())
    }
    pub fn next_frame(&mut self) -> io::Result<Option<Frame>> {
        self.drain();
        Ok(self.frames.pop_front())
    }
}
impl Drop for Transfer {
    fn drop(&mut self) {
        self.epoch.store(u64::MAX, Ordering::Release);
        // The worker also exits when the command sender is disconnected.
        // Replace it so the original channel closes before joining.
        let (dummy, _) = mpsc::sync_channel(1);
        let old = std::mem::replace(&mut self.tx, dummy);
        drop(old);
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
    }
}
fn frame(message: Message) -> Frame {
    Frame {
        message,
        blob: vec![],
    }
}
fn encode(data: &[u8], compress: bool) -> io::Result<Vec<u8>> {
    let mut out = vec![0];
    out.extend_from_slice(data);
    if compress {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(data)?;
        let bytes = z.finish()?;
        if bytes.len() < data.len() {
            out.clear();
            out.push(1);
            out.extend(bytes)
        }
    }
    Ok(out)
}
fn decode(data: &[u8], limit: usize) -> io::Result<Vec<u8>> {
    let Some((&flag, body)) = data.split_first() else {
        return Err(bad("empty chunk"));
    };
    let out = match flag {
        0 => body.to_vec(),
        1 => {
            let mut out = vec![];
            ZlibDecoder::new(body)
                .take(limit as u64 + 1)
                .read_to_end(&mut out)?;
            out
        }
        _ => return Err(bad("compression flag")),
    };
    if out.is_empty() || out.len() > limit {
        return Err(bad("chunk size"));
    }
    Ok(out)
}
fn bad(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}
struct ClipOut {
    id: String,
    blobs: Vec<Blob>,
    index: usize,
    offset: usize,
    stage: u8,
    compress: bool,
}
impl ClipOut {
    fn step(&mut self) -> io::Result<Option<Frame>> {
        if self.stage == 0 {
            self.stage = 1;
            return Ok(Some(frame(Message::ClipBegin {
                id: self.id.clone(),
            })));
        }
        if self.index == self.blobs.len() {
            self.stage = 2;
            return Ok(Some(frame(Message::ClipEnd {
                id: self.id.clone(),
            })));
        }
        if self.stage == 2 {
            return Ok(None);
        }
        let b = &self.blobs[self.index];
        let end = (self.offset + CHUNK).min(b.data.len());
        let blob = encode(&b.data[self.offset..end], self.compress)?;
        let f = Frame {
            message: Message::ClipChunk {
                id: self.id.clone(),
                index: self.index,
                offset: self.offset as u64,
            },
            blob,
        };
        self.offset = end;
        if end == b.data.len() {
            self.index += 1;
            self.offset = 0
        }
        Ok(Some(f))
    }
    fn done(&self) -> bool {
        self.stage == 2
    }
}
struct ClipIn {
    formats: Vec<ClipFormat>,
    data: Vec<Vec<u8>>,
    begun: bool,
}
impl ClipIn {
    fn new(formats: Vec<ClipFormat>, max: usize, per: usize) -> io::Result<Self> {
        if formats.is_empty() || formats.len() > 256 {
            return Err(bad("format count"));
        }
        let mut sum = 0u64;
        let mut names = std::collections::HashSet::new();
        for f in &formats {
            if f.name.is_empty()
                || f.name.len() > 256
                || f.name.contains('\0')
                || !names.insert(f.name.to_ascii_lowercase())
                || (forbidden(&f.name) && f.name != "CF_HDROP")
                || f.size > per as u64
                || (f.name == "CF_HDROP" && f.size != 0)
            {
                return Err(bad("format metadata"));
            }
            sum = sum
                .checked_add(f.size)
                .ok_or_else(|| bad("size overflow"))?;
        }
        if sum > max as u64 {
            return Err(bad("clipboard size limit"));
        }
        let data = vec![vec![]; formats.len()];
        Ok(Self {
            formats,
            data,
            begun: false,
        })
    }
    fn chunk(&mut self, index: usize, offset: u64, blob: &[u8]) -> io::Result<()> {
        if !self.begun {
            return Err(bad("not begun"));
        }
        let f = self.formats.get(index).ok_or_else(|| bad("format index"))?;
        let d = &mut self.data[index];
        if offset != d.len() as u64 || offset > f.size {
            return Err(bad("format offset"));
        }
        let bytes = decode(blob, CHUNK.min((f.size - offset) as usize))?;
        d.extend(bytes);
        Ok(())
    }
    fn finish(self) -> io::Result<(Vec<Blob>, bool)> {
        if !self.begun
            || self
                .formats
                .iter()
                .zip(&self.data)
                .any(|(f, d)| f.size != d.len() as u64)
        {
            return Err(bad("incomplete clipboard"));
        }
        let has = self.formats.iter().any(|f| f.name == "CF_HDROP");
        let mut blobs: Vec<_> = self
            .formats
            .into_iter()
            .zip(self.data)
            .filter(|(f, _)| f.name != "CF_HDROP")
            .map(|(f, data)| Blob { name: f.name, data })
            .collect();
        let equation = blobs.iter().any(|b| {
            matches!(
                b.name.to_ascii_lowercase().as_str(),
                "native" | "equation native" | "mathtype ef"
            )
        });
        let embed = blobs.iter().any(|b| {
            matches!(
                b.name.to_ascii_lowercase().as_str(),
                "embed source" | "embedded object" | "cf_embeddedobject"
            )
        });
        blobs.retain(|b| {
            !(equation && b.name == "HTML Format"
                || !embed && b.name == "Object Descriptor"
                || b.name.starts_with("Art::"))
        });
        Ok((blobs, has))
    }
}
struct Engine {
    policy: Policy,
    generation: u64,
    epoch: Arc<AtomicU64>,
    seq: Option<u32>,
    last_check: Instant,
    clips: HashMap<String, ClipIn>,
    clip_out: VecDeque<ClipOut>,
    senders: HashMap<String, Sender>,
    pending: HashMap<String, Sender>,
    pending_in: HashMap<String, Vec<FileItem>>,
    receivers: HashMap<String, Receiver>,
    cache: HashMap<String, PathBuf>,
    ready_clip: HashMap<String, Vec<Blob>>,
    ready_files: HashMap<String, Vec<PathBuf>>,
    output: VecDeque<ResultItem>,
    root: PathBuf,
    plan_tx: mpsc::Sender<(u64, String, io::Result<Option<Sender>>)>,
    plan_rx: mpsc::Receiver<(u64, String, io::Result<Option<Sender>>)>,
    plans: usize,
    planning: std::collections::HashMap<String, Arc<std::sync::atomic::AtomicBool>>,
    cancelled_plans: std::collections::HashSet<String>,
    #[cfg(test)]
    test_writes: Vec<(String, Vec<Blob>, Vec<PathBuf>)>,
}
impl Engine {
    fn new(policy: Policy, epoch: Arc<AtomicU64>) -> Self {
        let root = if !policy.config.files.receive_dir.is_empty() {
            PathBuf::from(&policy.config.files.receive_dir)
        } else if policy.config.files.deliver == FileDelivery::Folder {
            PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_else(|| ".".into()))
                .join("Downloads")
                .join("netclip")
        } else {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| ".".into()))
                .join("netclip")
                .join("staging")
        };
        let (plan_tx, plan_rx) = mpsc::channel();
        Self {
            plan_tx,
            plan_rx,
            plans: 0,
            planning: Default::default(),
            cancelled_plans: Default::default(),
            #[cfg(test)]
            test_writes: Vec::new(),
            policy,
            generation: 0,
            epoch,
            seq: None,
            last_check: Instant::now(),
            clips: HashMap::new(),
            clip_out: VecDeque::new(),
            senders: HashMap::new(),
            pending: HashMap::new(),
            pending_in: HashMap::new(),
            receivers: HashMap::new(),
            cache: HashMap::new(),
            ready_clip: HashMap::new(),
            ready_files: HashMap::new(),
            output: VecDeque::new(),
            root,
        }
    }
    fn emit(&mut self, f: Frame) {
        self.output.push_back(ResultItem {
            generation: self.generation,
            frame: Some(f),
            event: None,
        })
    }
    fn event(&mut self, e: TransferEvent) {
        self.output.push_back(ResultItem {
            generation: self.generation,
            frame: None,
            event: Some(e),
        })
    }
    fn reset(&mut self, g: u64) {
        self.generation = g;
        self.plans = 0;
        self.planning.clear();
        self.cancelled_plans.clear();
        self.clips.clear();
        self.clip_out.clear();
        self.senders.clear();
        self.pending.clear();
        self.pending_in.clear();
        self.receivers.clear();
        self.ready_clip.clear();
        self.ready_files.clear();
        self.output.clear();
        self.seq = None;
        self.last_check = Instant::now();
    }
    fn capture(&self) -> io::Result<(u32, Vec<Blob>, Vec<PathBuf>)> {
        let mut delays = self.policy.config.open_retry_ms.iter();
        loop {
            match clipboard::capture(self.policy.max_format(), |n, p| {
                if n == "CF_HDROP" {
                    self.policy.files_allowed(p)
                } else {
                    self.policy.allowed(n, p)
                }
            }) {
                Ok(v) => return Ok(v),
                Err(e) => match delays.next() {
                    Some(ms) if self.epoch.load(Ordering::Acquire) == self.generation => {
                        thread::sleep(Duration::from_millis((*ms).min(1000)))
                    }
                    _ => return Err(e),
                },
            }
        }
    }
    fn publish(&mut self) -> io::Result<()> {
        let cfg = &self.policy.config;
        if !cfg.enable {
            return Ok(());
        }
        let seq = clipboard::sequence();
        if self.seq == Some(seq) {
            return Ok(());
        }
        let (seq, mut blobs, paths) = self.capture()?;
        self.seq = Some(seq);
        self.policy.order(&mut blobs);
        if cfg.formats.inline_html_refs {
            for b in &mut blobs {
                if b.name == "HTML Format" {
                    b.data = crate::html::inline(&b.data, self.policy.max_format());
                }
            }
        }
        let paths = if cfg.sync_files { paths } else { vec![] };
        if blobs.is_empty() && paths.is_empty() {
            return Ok(());
        }
        let id = files::id();
        let mut formats: Vec<_> = blobs
            .iter()
            .map(|b| ClipFormat {
                name: b.name.clone(),
                size: b.data.len() as u64,
            })
            .collect();
        if !paths.is_empty() {
            formats.push(ClipFormat {
                name: "CF_HDROP".into(),
                size: 0,
            })
        }
        let total = blobs.iter().map(|b| b.data.len()).sum::<usize>();
        if total > self.policy.max_payload() {
            blobs.clear();
            formats.retain(|f| f.name == "CF_HDROP");
            self.event(TransferEvent::Error {
                reason: "剪贴板内容超过同步上限".into(),
            });
        }
        if !formats.is_empty() {
            self.emit(frame(Message::ClipAnnounce {
                id: id.clone(),
                formats,
            }));
            self.clip_out.push_back(ClipOut {
                id: id.clone(),
                blobs,
                index: 0,
                offset: 0,
                stage: 0,
                compress: self.policy.config.formats.compress,
            });
        }
        if !paths.is_empty() {
            let chunk = (self.policy.config.files.chunk_size_kb as usize).saturating_mul(1024);
            if self.plans >= 4 {
                return Err(bad("文件计划数量超过限制"));
            }
            self.plans += 1;
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            self.planning.insert(id.clone(), cancel.clone());
            let tx = self.plan_tx.clone();
            let epoch = self.epoch.clone();
            let generation = self.generation;
            thread::Builder::new()
                .name("netclip-file-plan".into())
                .spawn(move || {
                    let result =
                        Sender::plan_cancellable(&paths, generation, &epoch, chunk, &cancel);
                    let _ = tx.send((generation, id, result));
                })?;
        }
        Ok(())
    }
    fn planned(&mut self) {
        while let Ok((generation, id, result)) = self.plan_rx.try_recv() {
            if generation != self.generation {
                continue;
            }
            self.plans = self.plans.saturating_sub(1);
            self.planning.remove(&id);
            if self.cancelled_plans.remove(&id) {
                continue;
            }
            match result {
                Ok(Some(mut sender)) => {
                    sender.id = id.clone();
                    let bytes = sender.bytes();
                    let fc = &self.policy.config.files;
                    if bytes > fc.auto_transfer_max_mb.saturating_mul(1024 * 1024) {
                        match fc.over_threshold_action {
                            ThresholdAction::Ask => {
                                let name = sender.items[0].name.clone();
                                self.pending.insert(id.clone(), sender);
                                self.event(TransferEvent::DecisionRequired { id, name, bytes });
                                continue;
                            }
                            ThresholdAction::Skip => {
                                self.emit(frame(Message::FileCancel {
                                    id: id.clone(),
                                    reason: "超过文件传输阈值".into(),
                                }));
                                self.event(TransferEvent::Cancelled {
                                    id,
                                    reason: "超过文件传输阈值".into(),
                                });
                                continue;
                            }
                            ThresholdAction::Transfer => (),
                        }
                    }
                    self.emit(sender.begin());
                    self.senders.insert(id, sender);
                }
                Ok(None) => (),
                Err(err) => {
                    self.emit(frame(Message::FileCancel {
                        id,
                        reason: err.to_string(),
                    }));
                    self.event(TransferEvent::Error {
                        reason: err.to_string(),
                    });
                }
            }
        }
    }
    fn apply_clip(&mut self, id: &str, mut blobs: Vec<Blob>, paths: &[PathBuf]) -> io::Result<()> {
        blobs.retain(|b| self.policy.allowed(&b.name, ""));
        self.policy.order(&mut blobs);
        if blobs.is_empty() && paths.is_empty() {
            return Ok(());
        }
        #[cfg(test)]
        self.test_writes
            .push((id.into(), blobs.clone(), paths.to_vec()));
        #[cfg(not(test))]
        {
            let before = clipboard::sequence();
            let mut delays = self.policy.config.open_retry_ms.iter();
            let seq = loop {
                if clipboard::sequence() != before {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "剪贴板已被用户更改",
                    ));
                }
                match clipboard::write(&blobs, paths) {
                    Ok(seq) => break seq,
                    Err(e) if e.raw_os_error() == Some(5) => match delays.next() {
                        Some(ms) if self.epoch.load(Ordering::Acquire) == self.generation => {
                            thread::sleep(Duration::from_millis((*ms).min(1000)))
                        }
                        _ => return Err(e),
                    },
                    Err(e) => return Err(e),
                }
            };
            self.seq = Some(seq);
            if self.policy.config.formats.ole_finish {
                if let Err(e) = crate::ole::finish() {
                    self.event(TransferEvent::Error {
                        reason: e.to_string(),
                    });
                    if clipboard::owner_is_current() {
                        if let Ok(seq) = clipboard::write(&blobs, paths) {
                            self.seq = Some(seq);
                        }
                    }
                }
                self.seq = Some(clipboard::sequence());
            }
        }
        if !paths.is_empty() {
            self.event(TransferEvent::Delivered {
                id: id.into(),
                paths: paths.to_vec(),
            })
        }
        Ok(())
    }
    fn receive(&mut self, f: Frame) -> io::Result<()> {
        match f.message {
            Message::ClipAnnounce { id, formats } => {
                if self.clips.len() >= 8 {
                    return Err(bad("too many clipboard transfers"));
                }
                match ClipIn::new(formats, self.policy.max_payload(), self.policy.max_format()) {
                    Ok(c) if self.policy.config.enable => {
                        self.clips.insert(id, c);
                    }
                    _ => self.emit(frame(Message::ClipSkip {
                        id,
                        reason: "剪贴板内容超过限制或无效".into(),
                    })),
                }
            }
            Message::ClipBegin { id } => {
                let c = self.clips.get_mut(&id).ok_or_else(|| bad("unknown clip"))?;
                if c.begun {
                    return Err(bad("duplicate begin"));
                }
                c.begun = true;
            }
            Message::ClipChunk { id, index, offset } => self
                .clips
                .get_mut(&id)
                .ok_or_else(|| bad("unknown clip"))?
                .chunk(index, offset, &f.blob)?,
            Message::ClipEnd { id } => {
                let c = self.clips.remove(&id).ok_or_else(|| bad("unknown clip"))?;
                let (blobs, has) = c.finish()?;
                if has
                    && self.policy.config.sync_files
                    && self.policy.config.files.deliver == FileDelivery::Clipboard
                {
                    if let Some(paths) = self.ready_files.remove(&id) {
                        self.apply_clip(&id, blobs, &paths)?
                    } else {
                        self.ready_clip.insert(id.clone(), blobs);
                    }
                } else {
                    self.apply_clip(&id, blobs, &[])?
                }
                self.emit(frame(Message::ClipAck { id }));
            }
            Message::ClipAck { .. } => (),
            Message::ClipSkip { id, reason } => {
                self.clips.remove(&id);
                self.ready_clip.remove(&id);
                self.clip_out.retain(|c| c.id != id);
                self.event(TransferEvent::Cancelled { id, reason });
            }
            Message::FileBegin { id, files } => {
                if !self.policy.config.enable
                    || !self.policy.config.sync_files
                    || self.receivers.len() + self.pending_in.len() >= 4
                    || self.receivers.contains_key(&id)
                    || self.pending_in.contains_key(&id)
                {
                    return Err(bad("file transfer rejected"));
                }
                let bytes = files
                    .iter()
                    .try_fold(0u64, |n, f| n.checked_add(f.size))
                    .ok_or_else(|| bad("file size overflow"))?;
                let fc = &self.policy.config.files;
                if bytes > fc.auto_transfer_max_mb.saturating_mul(1024 * 1024) {
                    match fc.over_threshold_action {
                        ThresholdAction::Ask => {
                            let name = files.first().map(|f| f.name.clone()).unwrap_or_default();
                            self.pending_in.insert(id.clone(), files);
                            self.event(TransferEvent::DecisionRequired { id, name, bytes });
                            return Ok(());
                        }
                        ThresholdAction::Skip => {
                            self.emit(frame(Message::FileCancel {
                                id: id.clone(),
                                reason: "超过接收阈值".into(),
                            }));
                            self.event(TransferEvent::Cancelled {
                                id,
                                reason: "超过接收阈值".into(),
                            });
                            return Ok(());
                        }
                        ThresholdAction::Transfer => (),
                    }
                }
                self.accept_files(id, files)?;
            }
            Message::FileAck { id, skip } => self
                .senders
                .get_mut(&id)
                .ok_or_else(|| bad("unknown sender"))?
                .ack(skip)?,
            Message::FileChunk { id, index, offset } => self
                .receivers
                .get_mut(&id)
                .ok_or_else(|| bad("unknown file transfer"))?
                .chunk(index, offset, &f.blob)?,
            Message::FileEnd { id, index, sha256 } => self
                .receivers
                .get_mut(&id)
                .ok_or_else(|| bad("unknown file transfer"))?
                .end(index, &sha256)?,
            Message::FileDone { id } => {
                let r = self
                    .receivers
                    .remove(&id)
                    .ok_or_else(|| bad("unknown file transfer"))?;
                let (files, paths) = r.finish()?;
                for (h, p) in &files {
                    if !h.is_empty() {
                        self.cache.insert(h.clone(), p.clone());
                    }
                }

                if self.policy.config.files.deliver == FileDelivery::Clipboard {
                    if let Some(blobs) = self.ready_clip.remove(&id) {
                        self.apply_clip(&id, blobs, &paths)?
                    } else {
                        self.ready_files.insert(id, paths);
                    }
                } else {
                    self.event(TransferEvent::Delivered { id, paths });
                }
            }
            Message::FileCancel { id, reason } => {
                if let Some(cancel) = self.planning.get(&id) {
                    cancel.store(true, Ordering::Release);
                    self.cancelled_plans.insert(id.clone());
                }
                self.receivers.remove(&id);
                self.pending_in.remove(&id);
                self.senders.remove(&id);
                self.pending.remove(&id);
                self.clips.remove(&id);
                self.clip_out.retain(|c| c.id != id);
                self.ready_clip.remove(&id);
                self.ready_files.remove(&id);
                self.event(TransferEvent::Cancelled { id, reason });
            }
            _ => return Err(bad("unexpected transfer message")),
        }
        Ok(())
    }
    fn accept_files(&mut self, id: String, files: Vec<FileItem>) -> io::Result<()> {
        let (mut r, skip) = Receiver::begin(id.clone(), files, &self.root, &self.cache)?;
        if self.policy.config.files.deliver == FileDelivery::Clipboard {
            r.keep_for_cleanup()
        }
        self.receivers.insert(id.clone(), r);
        self.emit(frame(Message::FileAck { id, skip }));
        Ok(())
    }
    fn decide(&mut self, id: String, allow: bool) -> io::Result<()> {
        if let Some(files) = self.pending_in.remove(&id) {
            if allow {
                return self.accept_files(id, files);
            }
            self.emit(frame(Message::FileCancel {
                id: id.clone(),
                reason: "用户拒绝接收".into(),
            }));
            self.event(TransferEvent::Cancelled {
                id,
                reason: "用户拒绝接收".into(),
            });
            return Ok(());
        }
        let sender = self
            .pending
            .remove(&id)
            .ok_or_else(|| bad("unknown decision"))?;
        if allow {
            self.emit(sender.begin());
            self.senders.insert(id, sender);
        } else {
            self.emit(frame(Message::FileCancel {
                id: id.clone(),
                reason: "用户拒绝传输".into(),
            }));
            self.event(TransferEvent::Cancelled {
                id,
                reason: "用户拒绝传输".into(),
            });
        }
        Ok(())
    }
    fn cancel(&mut self, id: String) {
        if let Some(cancel) = self.planning.get(&id) {
            cancel.store(true, Ordering::Release);
            self.cancelled_plans.insert(id.clone());
        }
        self.pending.remove(&id);
        self.pending_in.remove(&id);
        self.senders.remove(&id);
        self.receivers.remove(&id);
        self.clips.remove(&id);
        self.ready_clip.remove(&id);
        self.ready_files.remove(&id);
        self.clip_out.retain(|c| c.id != id);
        self.emit(frame(Message::FileCancel {
            id: id.clone(),
            reason: "已取消".into(),
        }));
        self.event(TransferEvent::Cancelled {
            id,
            reason: "已取消".into(),
        });
    }
    fn step(&mut self) -> io::Result<()> {
        if let Some(c) = self.clip_out.front_mut() {
            let f = c.step()?;
            let done = c.done();
            if let Some(f) = f {
                self.emit(f)
            }
            if done {
                self.clip_out.pop_front();
            }
        } else {
            let id = self.senders.keys().find(|_| true).cloned();
            if let Some(id) = id {
                let sender = self.senders.get_mut(&id).unwrap();
                let f = sender.step()?;
                let done = sender.done();
                let total = sender.bytes();
                if let Some(f) = f {
                    let bytes = match f.message {
                        Message::FileChunk { .. } => sender.transferred(),
                        _ => 0,
                    };
                    self.emit(f);
                    if bytes > 0 {
                        self.event(TransferEvent::Progress {
                            id: id.clone(),
                            bytes,
                            total,
                        });
                    }
                }
                if done {
                    self.senders.remove(&id);
                }
            }
        }
        Ok(())
    }
}
fn transfer_id(m: &Message) -> Option<(&str, bool)> {
    match m {
        Message::ClipAnnounce { id, .. }
        | Message::ClipBegin { id }
        | Message::ClipChunk { id, .. }
        | Message::ClipEnd { id }
        | Message::ClipAck { id }
        | Message::ClipSkip { id, .. } => Some((id, false)),
        Message::FileBegin { id, .. }
        | Message::FileChunk { id, .. }
        | Message::FileEnd { id, .. }
        | Message::FileAck { id, .. }
        | Message::FileDone { id }
        | Message::FileCancel { id, .. } => Some((id, true)),
        _ => None,
    }
}
impl Engine {
    fn abort(&mut self, id: String, file: bool, reason: String) {
        self.clips.remove(&id);
        self.receivers.remove(&id);
        self.pending_in.remove(&id);
        self.ready_clip.remove(&id);
        self.ready_files.remove(&id);
        self.pending.remove(&id);
        self.senders.remove(&id);
        self.clip_out.retain(|c| c.id != id);
        let msg = if file {
            Message::FileCancel {
                id: id.clone(),
                reason: reason.clone(),
            }
        } else {
            Message::ClipSkip {
                id: id.clone(),
                reason: reason.clone(),
            }
        };
        self.emit(frame(msg));
        self.event(TransferEvent::Cancelled { id, reason });
    }
}
fn worker(
    policy: Policy,
    commands: mpsc::Receiver<Command>,
    out: mpsc::SyncSender<ResultItem>,
    epoch: Arc<AtomicU64>,
) {
    let mut e = Engine::new(policy, epoch.clone());
    let mut generation = 0;
    loop {
        let current = epoch.load(Ordering::Acquire);
        if current == u64::MAX {
            break;
        }
        if current != generation {
            generation = current;
            e.reset(current);
            if e.policy.config.files.deliver == FileDelivery::Clipboard {
                let _ = files::cleanup_staging(
                    &e.root,
                    Duration::from_secs(e.policy.config.files.staging_ttl_min.saturating_mul(60)),
                );
            }
        }
        if generation == 0 {
            // Do not consume commands while waiting for the new generation.
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        // Never wait for a full output channel. A reset can always interrupt backpressure.
        if let Some(item) = e.output.pop_front() {
            match out.try_send(item) {
                Ok(()) => (),
                Err(mpsc::TrySendError::Full(item)) => {
                    e.output.push_front(item);
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => break,
            }
        }
        if e.output.len() >= 32 {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        for _ in 0..16 {
            let cmd = match commands.try_recv() {
                Ok(c) => c,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => return,
            };
            if cmd.generation != generation {
                continue;
            }
            let failed_transfer = match &cmd.op {
                Op::Receive(f) => transfer_id(&f.message).map(|(id, file)| (id.to_owned(), file)),
                _ => None,
            };
            let result = match cmd.op {
                Op::Receive(f) => e.receive(f),
                Op::Decide(id, allow) => e.decide(id, allow),
                Op::Cancel(id) => {
                    e.cancel(id);
                    Ok(())
                }
            };
            if let Err(err) = result {
                if let Some((id, file)) = failed_transfer {
                    e.abort(id, file, err.to_string());
                }
                e.event(TransferEvent::Error {
                    reason: err.to_string(),
                });
            }
        }
        e.planned();
        if e.last_check.elapsed() >= Duration::from_millis(e.policy.config.debounce_ms.max(30)) {
            e.last_check = Instant::now();
            if let Err(err) = e.publish() {
                e.event(TransferEvent::Error {
                    reason: err.to_string(),
                });
            }
        }
        if e.output.is_empty() {
            if let Err(err) = e.step() {
                let ids: Vec<_> = e.senders.keys().cloned().collect();
                e.senders.clear();
                e.clip_out.clear();
                for id in ids {
                    e.emit(frame(Message::FileCancel {
                        id,
                        reason: err.to_string(),
                    }));
                }
                e.event(TransferEvent::Error {
                    reason: err.to_string(),
                });
            }
        }
        if e.output.is_empty() {
            thread::sleep(Duration::from_millis(2));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compression_bounds() {
        let data = vec![b'a'; CHUNK];
        let encoded = encode(&data, true).unwrap();
        assert_eq!(decode(&encoded, CHUNK).unwrap(), data);
        assert!(decode(&encoded, 10).is_err());
        assert!(decode(&[2, 1], 10).is_err());
    }
    #[test]
    fn strict_clip_offsets() {
        let formats = vec![ClipFormat {
            name: "CF_UNICODETEXT".into(),
            size: 3,
        }];
        let mut c = ClipIn::new(formats, 10, 10).unwrap();
        assert!(c.chunk(0, 0, &[0, 1]).is_err());
        c.begun = true;
        assert!(c.chunk(0, 1, &[0, 1]).is_err());
        c.chunk(0, 0, &[0, 1, 2, 3]).unwrap();
        assert!(c.finish().is_ok());
    }
    #[test]
    fn rejects_paths_and_oversize() {
        assert!(
            ClipIn::new(
                vec![ClipFormat {
                    name: "Shell IDList Array".into(),
                    size: 1
                }],
                10,
                10
            )
            .is_err()
        );
        assert!(
            ClipIn::new(
                vec![ClipFormat {
                    name: "CF_UNICODETEXT".into(),
                    size: 11
                }],
                10,
                20
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod transfer_integration {
    use super::*;
    use sha2::{Digest, Sha256};
    fn engine(root: &std::path::Path) -> Engine {
        let mut cfg = ClipboardConfig::default();
        cfg.files.receive_dir = root.to_string_lossy().into_owned();
        cfg.files.deliver = FileDelivery::Clipboard;
        cfg.files.auto_transfer_max_mb = 0;
        cfg.files.over_threshold_action = ThresholdAction::Ask;
        let mut e = Engine::new(Policy::new(cfg).unwrap(), Arc::new(AtomicU64::new(1)));
        e.reset(1);
        e
    }
    fn take_frame(e: &mut Engine) -> Option<Frame> {
        let i = e.output.iter().position(|o| o.frame.is_some())?;
        e.output.remove(i)?.frame
    }
    fn start(a: &mut Engine, source: &std::path::Path) -> String {
        let mut sender = Sender::plan(&[source.to_owned()], 1, &a.epoch, 1024)
            .unwrap()
            .unwrap();
        sender.id = "transfer".into();
        a.plans = 1;
        a.plan_tx
            .send((1, "transfer".into(), Ok(Some(sender))))
            .unwrap();
        a.planned();
        assert!(a.pending.contains_key("transfer"));
        "transfer".into()
    }
    fn clip(b: &mut Engine, id: &str) {
        b.receive(frame(Message::ClipAnnounce {
            id: id.into(),
            formats: vec![
                ClipFormat {
                    name: "CF_UNICODETEXT".into(),
                    size: 4,
                },
                ClipFormat {
                    name: "CF_HDROP".into(),
                    size: 0,
                },
            ],
        }))
        .unwrap();
        b.receive(frame(Message::ClipBegin { id: id.into() }))
            .unwrap();
        b.receive(Frame {
            message: Message::ClipChunk {
                id: id.into(),
                index: 0,
                offset: 0,
            },
            blob: encode(&[65, 0, 0, 0], false).unwrap(),
        })
        .unwrap();
        b.receive(frame(Message::ClipEnd { id: id.into() }))
            .unwrap();
    }
    fn complete(clip_first: bool) {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("file.txt");
        std::fs::write(&source, b"hello").unwrap();
        let mut a = engine(&temp.path().join("a"));
        let mut b = engine(&temp.path().join("b"));
        let id = start(&mut a, &source);
        a.decide(id.clone(), true).unwrap();
        if clip_first {
            clip(&mut b, &id);
        }
        b.receive(take_frame(&mut a).unwrap()).unwrap();
        assert!(b.pending_in.contains_key(&id));
        assert!(b.receivers.is_empty());
        b.decide(id.clone(), true).unwrap();
        while let Some(f) = take_frame(&mut b) {
            a.receive(f).unwrap();
        }
        let mut steps = 0;
        while a.senders.contains_key(&id) {
            steps += 1;
            assert!(steps < 100, "sender did not finish");
            a.step().unwrap();
            while let Some(f) = take_frame(&mut a) {
                b.receive(f).unwrap();
            }
        }
        if !clip_first {
            clip(&mut b, &id);
        }
        assert_eq!(b.test_writes.len(), 1);
        let (_, blobs, paths) = &b.test_writes[0];
        assert_eq!(blobs[0].data, vec![65, 0, 0, 0]);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"hello");
        assert!(b.receivers.is_empty());
    }
    #[test]
    fn both_approvals_and_cross_channel_order() {
        complete(true);
        complete(false);
    }
    #[test]
    fn reject_on_each_side_and_cancel_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("file");
        std::fs::write(&source, b"abc").unwrap();
        let mut a = engine(&temp.path().join("a"));
        let mut b = engine(&temp.path().join("b"));
        let id = start(&mut a, &source);
        a.decide(id.clone(), false).unwrap();
        b.receive(take_frame(&mut a).unwrap()).unwrap();
        assert!(a.pending.is_empty());
        assert!(b.receivers.is_empty());
        let id = start(&mut a, &source);
        a.decide(id.clone(), true).unwrap();
        b.receive(take_frame(&mut a).unwrap()).unwrap();
        b.decide(id.clone(), false).unwrap();
        a.receive(take_frame(&mut b).unwrap()).unwrap();
        assert!(a.senders.is_empty());
        assert!(b.pending_in.is_empty());
        let id = start(&mut a, &source);
        a.decide(id.clone(), true).unwrap();
        b.receive(take_frame(&mut a).unwrap()).unwrap();
        b.decide(id.clone(), true).unwrap();
        a.receive(take_frame(&mut b).unwrap()).unwrap();
        a.step().unwrap();
        b.receive(take_frame(&mut a).unwrap()).unwrap();
        let root = b.root.clone();
        assert!(std::fs::read_dir(&root).unwrap().count() > 0);
        a.cancel(id);
        b.receive(take_frame(&mut a).unwrap()).unwrap();
        assert!(b.receivers.is_empty());
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
    }
    #[test]
    fn invalid_offset_aborts_and_removes_partial() {
        let temp = tempfile::tempdir().unwrap();
        let mut b = engine(&temp.path().join("b"));
        let item = FileItem {
            name: "x".into(),
            rel: "x".into(),
            size: 1,
            mtime: None,
            sha256: Some(netclip_core::protocol::hex(&Sha256::digest(b"x"))),
            is_dir: false,
        };
        b.receive(frame(Message::FileBegin {
            id: "x".into(),
            files: vec![item],
        }))
        .unwrap();
        b.decide("x".into(), true).unwrap();
        let err = b
            .receive(Frame {
                message: Message::FileChunk {
                    id: "x".into(),
                    index: 0,
                    offset: 1,
                },
                blob: b"x".to_vec(),
            })
            .unwrap_err();
        b.abort("x".into(), true, err.to_string());
        assert!(b.receivers.is_empty());
        assert_eq!(std::fs::read_dir(&b.root).unwrap().count(), 0);
    }
}
