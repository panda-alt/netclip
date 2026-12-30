use netclip_core::ipc::{MAX_IPC_BYTES, UiCommand, UiResponse};
use std::{fs::OpenOptions, io::{BufRead, BufReader, Read, Write}, sync::mpsc, time::Duration};

fn request(pipe: &str, command: &UiCommand) -> Result<UiResponse, String> {
    let mut bytes = serde_json::to_vec(command).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    if bytes.len() > MAX_IPC_BYTES { return Err("请求超过大小限制".into()); }
    let mut file = OpenOptions::new().read(true).write(true).open(pipe).map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    let mut line = Vec::new();
    BufReader::new(file).take((MAX_IPC_BYTES + 1) as u64).read_until(b'\n', &mut line).map_err(|e| e.to_string())?;
    if line.len() > MAX_IPC_BYTES || !line.ends_with(b"\n") { return Err("后台响应不完整或过大".into()); }
    serde_json::from_slice(&line).map_err(|e| e.to_string())
}

pub enum Request { Command(UiCommand), ConfirmAutostart }
pub type Reply = (UiCommand, bool, Result<UiResponse, String>);
pub fn start() -> (mpsc::Sender<Request>, async_channel::Receiver<Reply>) {
    let (tx, rx) = mpsc::channel();
    let (out, incoming) = async_channel::unbounded();
    std::thread::spawn(move || {
        let pipe = netclip_core::ipc::pipe_name().map_err(|e| e.to_string());
        loop {
            let queued = match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(c) => c,
                Err(mpsc::RecvTimeoutError::Timeout) => Request::Command(UiCommand::GetStatus),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let (command, confirmation) = match queued {
                Request::Command(command) => (command, false),
                Request::ConfirmAutostart => (UiCommand::GetStatus, true),
            };
            let result = match &pipe {
                Ok(pipe) => request(pipe, &command),
                Err(e) => Err(e.clone()),
            };
            if out.send_blocking((command, confirmation, result)).is_err() { break; }
        }
    });
    (tx, incoming)
}

