use serde::{Deserialize,Serialize};
use crate::geometry::{Rect,Direction,Alignment,SharedBand};
use std::{fs, path::{Path,PathBuf}};
use thiserror::Error;
macro_rules! section {
    ($name:ident { $($field:ident : $ty:ty = $default:expr),* $(,)? }) => {
        #[derive(Clone,Serialize,Deserialize)]
        #[serde(default)]
        pub struct $name {$(pub $field:$ty),*}
        impl Default for $name {fn default()->Self {Self {$($field:$default),*}}}
    }
}
section!(DeviceConfig { name:String = String::new() });
section!(NetworkConfig {
    listen_host:String = "0.0.0.0".into(), listen_port:u16=24800, clip_port:u16=24801, file_port:u16=24802,
    peer_ip:String=String::new(), peer_port:u16=24800, nodelay:bool=true, input_queue_max:usize=256,
    move_coalesce_ms:u64=8, heartbeat_sec:f64=2., timeout_sec:f64=6., reconnect_interval_sec:f64=3.,
    connect_timeout_sec:f64=5., tcp_keepalive:bool=true, recapture_on_disconnect:bool=true
});
section!(LayoutConfig {
    peer_position:Direction=Direction::Right, local_screen:Option<Rect>=None,
    peer_screen:Rect=Rect::from([0,0,1920,1080]), edge_band_px:u32=2, warp_inset_px:u32=8,
    arm_delay_ms:u64=600, switch_cooldown_ms:u64=500, alignment:Alignment=Alignment::Center,
    shared_band:Option<SharedBand>=None, lock_mouse_on_drag:bool=true
});
#[derive(Clone,Copy,Serialize,Deserialize,PartialEq,Eq,Default)]
#[serde(rename_all="lowercase")]
pub enum InputBackend {#[default] Auto, Native, Python}
section!(InputConfig {
    share_mouse:bool=true, share_keyboard:bool=true, forward_media_keys:bool=false,
    backend:InputBackend=InputBackend::Auto, local_hotkeys:Vec<String>=vec!["ctrl+alt+del".into(),"ctrl+shift+esc".into()],
    hotkey_recapture:String="ctrl+alt+home".into(), hotkey_toggle:String="ctrl+alt+pause".into(), debug_keys:u32=0
});
#[derive(Clone,Copy,Serialize,Deserialize,PartialEq,Eq,Default)]
#[serde(rename_all="lowercase")]
pub enum ThresholdAction {#[default] Ask, Skip, Transfer}
#[derive(Clone,Copy,Serialize,Deserialize,PartialEq,Eq,Default)]
#[serde(rename_all="lowercase")]
pub enum FileDelivery {#[default] Folder, Clipboard}
section!(FilesConfig {
    auto_transfer_max_mb:u64=200, over_threshold_action:ThresholdAction=ThresholdAction::Ask,
    receive_dir:String=String::new(), deliver:FileDelivery=FileDelivery::Folder, staging_ttl_min:u64=120,
    chunk_size_kb:u32=1024, verify_sha256:bool=true
});
#[derive(Clone,Serialize,Deserialize)]
pub struct ProcessRule {pub process:String, #[serde(default)] pub exclude:Vec<String>}
section!(FormatsConfig {
    forward_all:bool=true, exclude:Vec<String>=vec!["^DataObject$".into(),"^Ole Private Data$".into()],
    exclude_by_process:Vec<ProcessRule>=vec![
        ProcessRule{process:"wpp.exe".into(),exclude:vec!["^Ole Private Data$".into()]},
        ProcessRule{process:"powerpnt.exe".into(),exclude:vec!["^Ole Private Data$".into()]},
        ProcessRule{process:"winword.exe".into(),exclude:vec![]}],
    per_format_max_mb:u64=100, compress:bool=true, inline_html_refs:bool=true, ole_finish:bool=false,
    allow_private:Vec<String>=vec![],
    paste_priority:Vec<String>=["PowerPoint 12.0 Shape","MathType 5.0 Equations","Equation Native","PNG","HTML Format","Rich Text Format","image/bmp","CF_ENHMETAFILE","CF_DIBV5","CF_DIB","CF_UNICODETEXT"].map(String::from).to_vec()
});
section!(ClipboardConfig {
    enable:bool=true, sync_text:bool=true, sync_rtf:bool=true, sync_html:bool=true, sync_image:bool=true,
    sync_files:bool=true, debounce_ms:u64=120, max_payload_mb:u64=50, open_retry_ms:Vec<u64>=vec![20,40,80,160,320],
    files:FilesConfig=FilesConfig::default(), formats:FormatsConfig=FormatsConfig::default()
});
section!(UiConfig {tray:bool=true,notify:bool=true});
section!(SecurityConfig {psk:String=String::new()});
section!(LoggingConfig {level:String="INFO".into(),file:String="netclip.log".into(),max_mb:u64=2,backups:u32=3});
section!(DebugConfig {mouse:bool=false,mouse_sample_every:u32=5,mouse_file:String=String::new(),client_sample_ms:u64=200,chain_lines:u32=0});
section!(Config {
    device:DeviceConfig=DeviceConfig::default(), network:NetworkConfig=NetworkConfig::default(),
    layout:LayoutConfig=LayoutConfig::default(), input:InputConfig=InputConfig::default(),
    clipboard:ClipboardConfig=ClipboardConfig::default(), ui:UiConfig=UiConfig::default(),
    security:SecurityConfig=SecurityConfig::default(), logging:LoggingConfig=LoggingConfig::default(), debug:DebugConfig=DebugConfig::default()
});
#[derive(Error,Debug)]
pub enum ConfigError {
    #[error("配置文件操作失败: {0}")] Io(#[from] std::io::Error),
    #[error("TOML 格式错误")] Parse,
    #[error("配置字段无效: {0}")] Invalid(String),
    #[error("配置已被外部修改，请重新加载")] Conflict,
}
impl Config {
    pub fn parse(text:&str)->Result<Self,ConfigError> {
        let raw:toml::Value=toml::from_str(text).map_err(|_|ConfigError::Parse)?;
        let mut config:Self=toml::from_str(text).map_err(|_|ConfigError::Parse)?;
        let network=raw.get("network");
        let has=|key:&str|network.and_then(|n|n.get(key)).is_some();
        let base=config.network.listen_port;
        if !has("clip_port") {config.network.clip_port=base.checked_add(1).ok_or_else(||ConfigError::Invalid("network.clip_port".into()))?;}
        if !has("file_port") {config.network.file_port=base.checked_add(2).ok_or_else(||ConfigError::Invalid("network.file_port".into()))?;}
        if !has("peer_port") || config.network.peer_port==0 {config.network.peer_port=base;}
        Ok(config)
    }
    pub fn validate(&self)->Result<(),ConfigError> {
        let bad=|s:&str| Err(ConfigError::Invalid(s.into()));
        let n=&self.network;
        if n.listen_port==0 || n.clip_port==0 || n.file_port==0 || n.peer_port==0 || n.peer_port>65533 ||
          n.listen_port==n.clip_port || n.listen_port==n.file_port || n.clip_port==n.file_port {return bad("network ports")}
        if !n.heartbeat_sec.is_finite() || n.heartbeat_sec<=0. || !n.timeout_sec.is_finite() || n.timeout_sec<=n.heartbeat_sec ||
          !n.connect_timeout_sec.is_finite() || n.connect_timeout_sec<=0. || !n.reconnect_interval_sec.is_finite() || n.reconnect_interval_sec<=0. || n.input_queue_max==0 {return bad("network timing/queue")}
        if !self.layout.peer_screen.valid() || self.layout.local_screen.is_some_and(|r| !r.valid()) || self.layout.shared_band.is_some_and(|b| !b.valid()) {return bad("layout")}
        if self.security.psk.trim().is_empty() {return bad("security.psk")}
        let c=&self.clipboard;
        if c.max_payload_mb==0 || c.formats.per_format_max_mb==0 || c.files.chunk_size_kb==0 || c.files.chunk_size_kb>16384 {return bad("clipboard limits")}
        if !c.files.verify_sha256 {return bad("clipboard.files.verify_sha256 must be true in protocol v2")}
        for p in c.formats.exclude.iter().chain(c.formats.allow_private.iter()).chain(c.formats.exclude_by_process.iter().flat_map(|r| r.exclude.iter())) {
            if regex::Regex::new(p).is_err() {return bad("clipboard.formats.exclude")}
        }
        if c.formats.exclude_by_process.iter().any(|r| r.process.trim().is_empty()) {return bad("clipboard.formats.exclude_by_process")}
        Ok(())
    }
}
pub struct ConfigFile {pub path:PathBuf, pub doc:toml_edit::DocumentMut, pub config:Config, original:Option<String>}
impl ConfigFile {
    pub fn load(path:impl AsRef<Path>)->Result<Self,ConfigError> {
        let path=path.as_ref().to_owned(); let original=match fs::read_to_string(&path) {Ok(s)=>Some(s),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>None,Err(e)=>return Err(e.into())};
        let mut doc=original.as_deref().unwrap_or("").parse::<toml_edit::DocumentMut>().map_err(|_|ConfigError::Parse)?;
        // Python backend is retired. Keep the rest of the document intact.
        if doc.get("input").and_then(|v|v.get("backend")).and_then(|v|v.as_str())==Some("python") {
            let item=&mut doc["input"]["backend"]; let decor=item.as_value().map(|v|v.decor().clone());
            *item=toml_edit::value("native"); if let Some(d)=decor {if let Some(v)=item.as_value_mut(){*v.decor_mut()=d;}}
        }
        let config=Config::parse(&doc.to_string())?;
        Ok(Self{path,doc,config,original})
    }
    pub fn set(&mut self, section:&[&str],key:&str,v:impl Into<toml_edit::Value>)->Result<(),ConfigError> {
        let mut item=self.doc.as_item_mut();
        for s in section {
            if item.get(s).is_none() {item[s]=toml_edit::Item::Table(toml_edit::Table::new());}
            if !item[s].is_table() {return Err(ConfigError::Invalid((*s).into()))}
            item=&mut item[s];
        }
        let mut value=v.into();
        if let Some(old)=item.get(key).and_then(|i|i.as_value()) {*value.decor_mut()=old.decor().clone();}
        item[key]=toml_edit::Item::Value(value); Ok(())
    }
    pub fn reload_typed(&mut self)->Result<(),ConfigError> {
        self.config=Config::parse(&self.doc.to_string())?; Ok(())
    }
    pub fn save(&mut self)->Result<(),ConfigError> {
        self.reload_typed()?; self.config.validate()?;
        let current=match fs::read_to_string(&self.path) {Ok(s)=>Some(s),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>None,Err(e)=>return Err(e.into())};
        if current!=self.original {return Err(ConfigError::Conflict)}
        let text=self.doc.to_string();
        let parent=self.path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let mut tmp=tempfile::NamedTempFile::new_in(parent)?;
        use std::io::Write; tmp.write_all(text.as_bytes())?; tmp.as_file().sync_all()?;
        tmp.persist(&self.path).map_err(|e|ConfigError::Io(e.error))?;
        self.original=Some(text); Ok(())
    }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn migration_preserves_unknown_comments_and_conflict(){
        let d=tempfile::tempdir().unwrap(); let p=d.path().join("config.toml");
        fs::write(&p,"# keep\n[security]\npsk='test'\n[input]\nbackend='python' # old\n[custom]\nx=1\n").unwrap();
        let mut c=ConfigFile::load(&p).unwrap(); c.set(&["device"],"name","test").unwrap(); c.save().unwrap();
        let s=fs::read_to_string(&p).unwrap(); assert!(s.contains("# keep")&&s.contains("# old")&&s.contains("[custom]"));
        assert!(matches!(c.config.input.backend,InputBackend::Native)); fs::write(&p,"# changed").unwrap();
        assert!(matches!(c.save(),Err(ConfigError::Conflict)));
    }
}

impl ConfigFile {
    pub fn text(&self)->String {self.doc.to_string()}
    pub fn revision(&self)->String {crate::ipc::revision(&self.text())}
    pub fn replace_text(&mut self,text:&str,expected:&str)->Result<(),ConfigError> {
        if self.revision()!=expected {return Err(ConfigError::Conflict)}
        let doc=text.parse::<toml_edit::DocumentMut>().map_err(|_|ConfigError::Parse)?;
        let cfg=Config::parse(text)?;
        cfg.validate()?;
        let old_doc=std::mem::replace(&mut self.doc,doc);
        let old_config=std::mem::replace(&mut self.config,cfg);
        if let Err(e)=self.save() {self.doc=old_doc;self.config=old_config;return Err(e)}
        Ok(())
    }
}
#[cfg(test)] mod apply_tests {
 use super::*;
 #[test] fn save_apply_validates_and_detects_conflict() {
  let d=tempfile::tempdir().unwrap();let p=d.path().join("config.toml");
  fs::write(&p,"[security]\npsk='test'\n").unwrap();
  let mut c=ConfigFile::load(&p).unwrap();let rev=c.revision();
  assert!(c.replace_text("[security]\npsk=''", &rev).is_err());
  assert!(matches!(c.replace_text("[security]\npsk='test'", "wrong"),Err(ConfigError::Conflict)));
  c.replace_text("# updated\n[security]\npsk='test'\n",&rev).unwrap();
  let rev=c.revision();fs::write(&p,"# outside").unwrap();
  assert!(matches!(c.replace_text("[security]\npsk='test'",&rev),Err(ConfigError::Conflict)));
  assert_eq!(fs::read_to_string(&p).unwrap(),"# outside");
 }
}

#[cfg(test)] mod extra_config_tests {
 use super::*;
 #[test] fn dynamic_ports_and_private_patterns() {
  let mut c=Config::parse("[network]\nlisten_port=30000\n[security]\npsk='test'\n").unwrap();
  assert_eq!((c.network.clip_port,c.network.file_port,c.network.peer_port),(30001,30002,30000));
  c.clipboard.formats.allow_private.push("[".into());assert!(c.validate().is_err());
 }
}

/// Resolve the log file relative to the directory containing the configuration.
pub fn resolve_log_path(config_dir: &std::path::Path, file: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(file);
    if path.is_absolute() { path.to_owned() } else { config_dir.join(path) }
}

#[cfg(test)]
mod log_path_tests {
    use super::resolve_log_path;
    use std::path::{Path, PathBuf};
    #[test]
    fn log_paths_use_configuration_directory() {
        let base = Path::new(r"C:\Netclip\settings");
        assert_eq!(resolve_log_path(base, "netclip.log"), base.join("netclip.log"));
        assert_eq!(resolve_log_path(base, r"logs\netclip.log"), base.join(r"logs\netclip.log"));
        let absolute = PathBuf::from(r"C:\Logs\netclip.log");
        assert_eq!(resolve_log_path(base, absolute.to_str().unwrap()), absolute);
    }
}
