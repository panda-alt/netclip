use serde::{Serialize,Deserialize};
use crate::{input::InputEvent,geometry::{Rect,SharedBand,Direction}};
use thiserror::Error;
use sha2::{Sha256,Digest};
pub const VERSION:u16=2;
pub const HEADER_SIZE:usize=14;
pub const MAX_JSON:usize=4*1024*1024;
pub const MAX_FRAME:usize=64*1024*1024;
const MAGIC:[u8;2]=*b"NC";
pub type Generation=u64;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Channel {Input,Clipboard,File}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct Hello {
    pub session:String,pub version:u16,pub name:String,pub nonce:String,pub tag:String,pub channel:Channel,
    pub screen:Rect,pub band:SharedBand,pub direction:Direction
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct FileItem {pub name:String,pub size:u64,pub mtime:Option<i64>,pub rel:String,#[serde(default)] pub is_dir:bool,#[serde(default)] pub sha256:Option<String>}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct ClipFormat {pub name:String,pub size:u64}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(tag="type",content="data",rename_all="snake_case")]
pub enum Message {
    Hello(Hello), HelloAck{tag:String}, HelloReject{reason:String}, Ping{sequence:u64}, Pong{sequence:u64}, Bye,
    Input(InputEvent), Enter{ratio:f64}, Leave, ReleaseAll,
    ClipAnnounce{id:String,formats:Vec<ClipFormat>}, ClipBegin{id:String},
    ClipChunk{id:String,index:usize,offset:u64}, ClipEnd{id:String}, ClipAck{id:String}, ClipSkip{id:String,reason:String},
    FileBegin{id:String,files:Vec<FileItem>}, FileChunk{id:String,index:usize,offset:u64},
    FileEnd{id:String,index:usize,sha256:String}, FileCancel{id:String,reason:String}, FileAck{id:String,skip:Vec<usize>}, FileDone{id:String}
}
#[derive(Debug,Error)]
pub enum ProtocolError {
    #[error("invalid frame header")] Header,
    #[error("frame exceeds limit")] Limit,
    #[error("invalid frame length")] Length,
    #[error("invalid JSON: {0}")] Json(#[from] serde_json::Error),
    #[error("invalid transfer: {0}")] Transfer(&'static str)
}
#[derive(Debug,Clone)]
pub struct Frame {pub message:Message,pub blob:Vec<u8>}
impl Frame {
    pub fn encode(&self)->Result<Vec<u8>,ProtocolError> {
        let json=serde_json::to_vec(&self.message)?;
        if json.len()>MAX_JSON || HEADER_SIZE+json.len()+self.blob.len()>MAX_FRAME {return Err(ProtocolError::Limit)}
        let mut out=Vec::with_capacity(HEADER_SIZE+json.len()+self.blob.len());
        out.extend_from_slice(&MAGIC); out.extend_from_slice(&[0,0]);
        out.extend_from_slice(&(json.len() as u32).to_be_bytes());out.extend_from_slice(&(self.blob.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0,0]);out.extend_from_slice(&json);out.extend_from_slice(&self.blob);Ok(out)
    }
    pub fn decode(raw:&[u8])->Result<Self,ProtocolError> {
        let (j,b)=frame_lengths(raw)?;
        if raw.len()!=HEADER_SIZE+j+b {return Err(ProtocolError::Length)}
        Ok(Self{message:serde_json::from_slice(&raw[HEADER_SIZE..HEADER_SIZE+j])?,blob:raw[HEADER_SIZE+j..].to_vec()})
    }
}
/// Read the fixed header before allocating the remaining bytes.
pub fn frame_lengths(header:&[u8])->Result<(usize,usize),ProtocolError> {
    if header.len()<HEADER_SIZE || header[0..2]!=MAGIC || header[2..4]!=[0,0] || header[12..14]!=[0,0] {return Err(ProtocolError::Header)}
    let j=u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize;
    let b=u32::from_be_bytes(header[8..12].try_into().unwrap()) as usize;
    if j>MAX_JSON || j as u64+b as u64+HEADER_SIZE as u64>MAX_FRAME as u64 {return Err(ProtocolError::Limit)}
    Ok((j,b))
}
/// Tracks one file. The caller writes a chunk only after this check succeeds.
pub struct FileReceiverState {size:u64,offset:u64,hash:Sha256}
impl FileReceiverState {
    pub fn new(size:u64)->Self {Self{size,offset:0,hash:Sha256::new()}}
    pub fn offset(&self)->u64 {self.offset}
    pub fn chunk(&mut self,offset:u64,bytes:&[u8])->Result<(),ProtocolError> {
        if offset!=self.offset || bytes.is_empty() || bytes.len() as u64>self.size-self.offset {return Err(ProtocolError::Transfer("offset or size"))}
        self.hash.update(bytes);self.offset+=bytes.len() as u64;Ok(())
    }
    pub fn finish(self,expected:&str)->Result<(),ProtocolError> {
        if self.offset!=self.size {return Err(ProtocolError::Transfer("incomplete"))}
        let actual=hex(&self.hash.finalize());
        if actual!=expected.to_ascii_lowercase() {return Err(ProtocolError::Transfer("digest"))}
        Ok(())
    }
}
pub fn hex(bytes:&[u8])->String {bytes.iter().map(|b|format!("{b:02x}")).collect()}
#[cfg(test)] mod tests {
use super::*;
#[test] fn frame_roundtrip_and_bounds(){
 let f=Frame{message:Message::Ping{sequence:42},blob:vec![1,2]};let raw=f.encode().unwrap();
 let out=Frame::decode(&raw).unwrap();assert!(matches!(out.message,Message::Ping{sequence:42}));assert_eq!(out.blob,vec![1,2]);
 assert!(Frame::decode(&raw[..raw.len()-1]).is_err());
 let mut hdr=raw;hdr[8..12].copy_from_slice(&u32::MAX.to_be_bytes());assert!(frame_lengths(&hdr).is_err());
}
#[test] fn empty_and_strict_files(){
 let empty=hex(&Sha256::digest([]));assert!(FileReceiverState::new(0).finish(&empty).is_ok());
 let mut f=FileReceiverState::new(3);assert!(f.chunk(1,b"a").is_err());assert!(f.chunk(0,b"abcd").is_err());
 f.chunk(0,b"abc").unwrap();assert!(f.finish(&hex(&Sha256::digest(b"abc"))).is_ok());
 assert!(FileReceiverState::new(1).finish(&empty).is_err());
 assert!(FileReceiverState::new(0).finish("bad").is_err());
}
}


impl Message {
    pub fn channel(&self)->Channel {
        match self {
            Self::ClipAnnounce{..}|Self::ClipBegin{..}|Self::ClipChunk{..}|Self::ClipEnd{..}|Self::ClipAck{..}|Self::ClipSkip{..}=>Channel::Clipboard,
            Self::FileBegin{..}|Self::FileChunk{..}|Self::FileEnd{..}|Self::FileCancel{..}|Self::FileAck{..}|Self::FileDone{..}=>Channel::File,
            _=>Channel::Input
        }
    }
}



