use netclip_core::{config::{Config,ConfigFile,ConfigError},geometry::ScreenLayout,input::{ControlMachine,ControlAction,ControlState,InputEvent},protocol::{Message,Channel},ipc::{UiCommand,UiResponse,UiStatus,PendingTransfer,TransferProgress}};
use netclip_runtime::{Runtime,RuntimeHandle,RuntimeEvent,control::ControlServer};
use netclip_input::{Hooks,HookEvent,Hotkeys,Action,Injector,virtual_rect};
use netclip_transfer::{Transfer,TransferEvent};
use crate::tray::{Tray,TrayAction};
use std::{io::{self,Write},path::{Path,PathBuf},sync::mpsc,process::Command,time::{Instant,Duration}};
fn config_path(args:&[String])->PathBuf {
    if let Some(i)=args.iter().position(|s|s=="--config") {if let Some(p)=args.get(i+1){return PathBuf::from(p)}}
    if let Some(p)=std::env::var_os("NETCLIP_CONFIG"){return p.into()}
    std::env::current_exe().unwrap_or_default().parent().unwrap_or(Path::new(".")).join("config.toml")
}
fn open_settings(path:&Path)->io::Result<()> {
    let exe=std::env::current_exe()?.with_file_name("netclip-settings.exe");
    Command::new(exe).arg("--config").arg(path).spawn()?;Ok(())
}
fn elevated()->bool {
    use windows_sys::Win32::{Foundation::CloseHandle,Security::{GetTokenInformation,TokenElevation,TOKEN_ELEVATION},System::Threading::{GetCurrentProcess,OpenProcessToken}};
    unsafe {
        let mut token=std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(),8,&mut token)==0 {return false}
        let mut elevation:TOKEN_ELEVATION=std::mem::zeroed();let mut size=0;
        let ok=GetTokenInformation(token,TokenElevation,(&mut elevation as *mut TOKEN_ELEVATION).cast(),std::mem::size_of::<TOKEN_ELEVATION>() as u32,&mut size);
        CloseHandle(token);ok!=0 && elevation.TokenIsElevated!=0
    }
}
fn current_buttons()->u8 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    [1,2,4,5,6].iter().enumerate().fold(0,|mask,(i,vk)| {
        if unsafe {GetAsyncKeyState(*vk)}<0 {mask|(1<<i)} else {mask}
    })
}
fn elevate(path:&Path)->io::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use std::os::windows::ffi::OsStrExt;
    let verb:Vec<u16>="runas".encode_utf16().chain(Some(0)).collect();
    let exe:Vec<u16>=std::env::current_exe()?.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut params:Vec<u16>="--config \"".encode_utf16().collect();
    params.extend(path.as_os_str().encode_wide());params.extend("\"".encode_utf16());params.push(0);
    let result=unsafe{ShellExecuteW(std::ptr::null_mut(),verb.as_ptr(),exe.as_ptr(),params.as_ptr(),std::ptr::null(),1)};
    if result as isize<=32 {return Err(io::Error::other("管理员重启已取消或失败"))}Ok(())
}
fn show_startup_error(error: &(dyn std::error::Error + 'static), path: &Path) {
    let mut kind="startup".to_string();
    let mut port=0u16;
    let mut code=0i32;
    let mut service="网络".to_string();
    if let Some(e)=error.downcast_ref::<io::Error>() {
        if let Some(bind)=e.get_ref().and_then(|e|e.downcast_ref::<netclip_core::startup_error::BindFailure>()) {
            port=bind.port;
            service=bind.service.to_string();
            code=bind.source.raw_os_error().unwrap_or(0);
            kind=if bind.source.kind()==io::ErrorKind::AddrInUse || code==10048 {"occupied"} else {"bind"}.into();
        } else { code=e.raw_os_error().unwrap_or(0); }
    }
    if error.downcast_ref::<ConfigError>().is_some() { kind="config".into(); }
    let launched=std::env::current_exe().ok().and_then(|p| {
        Command::new(p.with_file_name("netclip-settings.exe"))
            .args(["--startup-error", &kind, &port.to_string(), &code.to_string(), &service]).arg("--config").arg(path)
            .spawn().ok()
    }).is_some();
    if !launched {
        // The settings executable may be missing or damaged.
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let text:Vec<u16>="Netclip 无法启动。请检查端口占用和安装文件。".encode_utf16().chain(Some(0)).collect();
        let title:Vec<u16>="Netclip 启动失败".encode_utf16().chain(Some(0)).collect();
        unsafe{MessageBoxW(std::ptr::null_mut(),text.as_ptr(),title.as_ptr(),MB_OK|MB_ICONERROR);}
    }
}fn initial(path:&Path)->Result<ConfigFile,Box<dyn std::error::Error>> {
    let mut f=ConfigFile::load(path)?;
    if !path.exists() {
        let mut key=netclip_core::auth::nonce().to_vec();key.extend_from_slice(&netclip_core::auth::nonce());
        let mut defaults=Config::default();defaults.security.psk=netclip_core::protocol::hex(&key);
        f.doc=toml::to_string_pretty(&defaults)?.parse()?;f.save()?;
    }
    f.config.validate()?;Ok(f)
}
struct Components {
    net:RuntimeHandle,events:mpsc::Receiver<RuntimeEvent>, hooks:Option<Hooks>, hook_events:mpsc::Receiver<HookEvent>,
    transfer:Transfer,inject:Injector,machine:ControlMachine, connected:Option<u64>, receiving:bool,
    paused:bool,input_ready:bool,physical_buttons:u8,peer:Option<String>,coalesce_ms:u64,movement:Option<(InputEvent,u64)>,pending:Vec<PendingTransfer>,progress:Vec<TransferProgress>, notices:Vec<String>, pending_frames:std::collections::VecDeque<netclip_core::protocol::Frame>
    ,diagnostics:crate::diagnostics::Diagnostics
}
impl Components {
 fn start(mut c:Config,paused:bool,no_hooks:bool,base:&Path)->io::Result<Self> {
    if no_hooks {
        c.network.peer_ip.clear();c.network.listen_host="127.0.0.1".into();
        c.security.psk=netclip_core::protocol::hex(&netclip_core::auth::nonce());
        c.clipboard.enable=false;c.input.share_mouse=false;c.input.share_keyboard=false;
        c.debug.mouse=false;c.debug.chain_lines=0;c.input.debug_keys=0;
    }
    let coalesce_ms=c.network.move_coalesce_ms;
    let local=c.layout.local_screen.unwrap_or_else(virtual_rect);
    if !local.valid(){return Err(io::Error::other("invalid desktop size"))}
    c.layout.local_screen=Some(local);
    let layout=ScreenLayout{local,peer:c.layout.peer_screen,direction:c.layout.peer_position,
        local_band:c.layout.shared_band.unwrap_or_default(),peer_band:Default::default(),inset:c.layout.warp_inset_px};
    let mut machine=ControlMachine::new(layout);
    machine.share_mouse=c.input.share_mouse;machine.share_keyboard=c.input.share_keyboard;
    machine.alignment=c.layout.alignment;machine.edge_band_px=c.layout.edge_band_px;machine.lock_on_drag=c.layout.lock_mouse_on_drag;machine.cooldown_ms=c.layout.switch_cooldown_ms;machine.arm_delay_ms=c.layout.arm_delay_ms;
    if paused {machine.pause();}
    let hotkeys=Hotkeys::new(&c.input.hotkey_recapture,&c.input.hotkey_toggle,&c.input.local_hotkeys,c.input.forward_media_keys)?;
    let diagnostics=crate::diagnostics::Diagnostics::new(&c,base);
    let transfer=Transfer::new(c.clipboard.clone())?;
    let (mut hooks,hook_events)=if no_hooks {
        let (_,rx)=mpsc::channel();(None,rx)
    } else {let (h,rx)=Hooks::start_with_debug(c.network.input_queue_max,hotkeys,c.input.debug_keys)?;(Some(h),rx)};
    let (net,events)=match Runtime::start(c) {Ok(v)=>v,Err(e)=>{if let Some(h)=hooks.as_mut(){h.stop()}return Err(e)}};
    Ok(Self{net,events,hooks,hook_events,transfer,inject:Injector::new(),machine,connected:None,receiving:false,paused,input_ready:false,physical_buttons:if no_hooks {0}else{current_buttons()},peer:None,coalesce_ms,movement:None,pending:vec![],progress:vec![],notices:vec![],pending_frames:Default::default(),diagnostics})
 }
 fn release(&mut self) {
    self.movement=None;
    self.set_remote(false);
    let _=self.net.send(Message::ReleaseAll,vec![]);
    let _=self.inject.release_all();self.receiving=false;
    self.machine.return_local(0);
 }
 fn stop(&mut self) {
    self.release();if let Some(h)=self.hooks.as_mut(){h.stop();}
    // Allow the single writer to flush the release before closing the sockets.
    std::thread::sleep(Duration::from_millis(30));self.net.shutdown();self.transfer.reset(0);
 }
 fn set_remote(&self,remote:bool) {if let Some(h)=self.hooks.as_ref(){h.control().set_remote(remote);}}
 fn pause(&mut self,paused:bool) {
    if paused==self.paused{return}
    self.release();self.paused=paused;
    if paused {self.machine.pause();} else {self.machine.resume();}
 }
 fn actions(&mut self,actions:Vec<ControlAction>,now:u64) {
    for a in actions {
        let msg=match a {
          ControlAction::Enter{ratio}=>{
              self.receiving=false;
              let _=self.inject.release_all();
              self.set_remote(true);Some(Message::Enter{ratio})
          },
          ControlAction::Leave=>{self.set_remote(false);Some(Message::Leave)},
            ControlAction::ReleaseAll=>Some(Message::ReleaseAll),
          ControlAction::Forward(e)=>{self.diagnostics.event(now,"forward",e);Some(Message::Input(e))},
            ControlAction::Warp{x,y}=>{if self.inject.warp(x,y).is_ok(){self.machine.note_absolute_position(x,y);}None}
        };
        if let Some(m)=msg {if self.net.send(m,vec![]).is_err(){self.release();self.net.disconnect();break}}
    }
 }
 fn flush_move(&mut self,now:u64) {
    if let Some((e,_))=self.movement.take() {
        let actions=self.machine.process(e,now);self.actions(actions,now);
    }
 }
 fn hook_input(&mut self,e:InputEvent,now:u64) {
    self.diagnostics.event(now,"hook",e);
    if self.coalesce_ms>0 && self.machine.state==ControlState::Remote && matches!(e,InputEvent::Move{..}) {
        if let (Some((InputEvent::Move{x,y,dx,dy},_)),InputEvent::Move{x:nx,y:ny,dx:ndx,dy:ndy})=(&mut self.movement,e) {
            *x=nx;*y=ny;*dx=dx.saturating_add(ndx);*dy=dy.saturating_add(ndy);
        } else {self.movement=Some((e,now));}
    } else {
        self.flush_move(now);
        let actions=self.machine.process(e,now);self.actions(actions,now);
    }
 }
 fn transfer_output(&mut self,out:netclip_transfer::Output) {
    self.pending_frames.extend(out.frames);
    for e in out.events {match e {
      TransferEvent::DecisionRequired{id,name,bytes}=>{self.notices.push(format!("文件 {name} 等待确认，请打开设置。"));self.pending.push(PendingTransfer{id,name,bytes})},
      TransferEvent::Cancelled{id,..}=>{self.pending.retain(|p|p.id!=id);self.progress.retain(|p|p.id!=id)},
      TransferEvent::Progress{id,bytes,total}=>{self.progress.retain(|p|p.id!=id);if bytes<total {self.progress.push(TransferProgress{id,bytes,total})}},
      TransferEvent::Delivered{id,paths}=>{self.pending.retain(|p|p.id!=id);self.progress.retain(|p|p.id!=id);if !paths.is_empty(){self.notices.push(format!("文件已保存到 {}",paths[0].display()))}},
      TransferEvent::Error{reason}=>log(&reason),
    }}
 }
 fn step(&mut self,now:u64) {
    while let Ok(e)=self.events.try_recv() {match e {
      RuntimeEvent::Connected{generation,screen,band,direction,peer}=>{
        write_log(1,"对端已连接");
        self.peer=Some(peer);self.connected=Some(generation);self.input_ready=direction==self.machine.layout.direction.opposite();self.machine.layout.peer=screen;self.machine.layout.peer_band=band;
        self.transfer.reset(generation);
      },
      RuntimeEvent::Disconnected{..}=>{
        write_log(2,"对端已断开");
        self.release();self.input_ready=false;self.connected=None;self.peer=None;self.transfer.reset(0);self.pending.clear();self.progress.clear();self.pending_frames.clear();
      },
      RuntimeEvent::Received{generation,frame} if self.connected==Some(generation)=>{
        match frame.message {
          Message::Enter{ratio}=>{
            let spans=self.machine.layout.shared_spans(self.machine.alignment);
            if self.input_ready && !self.paused && ratio.is_finite() && (0.0..=1.0).contains(&ratio) && spans.is_some() && self.machine.peer_enter(now) {
                let l=self.machine.layout;let band=spans.unwrap().0;
                let (x,y)=ScreenLayout::entry(l.local,l.direction,band,ratio,l.inset);
                self.receiving=self.inject.warp(x,y).is_ok();
                if self.receiving {self.machine.note_absolute_position(x,y);}
                if !self.receiving {let _=self.net.send(Message::ReleaseAll,vec![]);}
            } else {let _=self.net.send(Message::ReleaseAll,vec![]);}
          },
          Message::Input(e) if self.receiving=>{self.diagnostics.event(now,"receive",e);if self.inject.apply(&e).is_err(){self.release();self.net.disconnect();}else{if let InputEvent::Move{x,y,..}=e {self.machine.note_absolute_position(x,y);}self.diagnostics.event(now,"inject",e);}},
          Message::ReleaseAll=>{let _=self.inject.release_all();self.receiving=false;self.machine.return_local(now);self.set_remote(false);},
          Message::Leave=>{let _=self.inject.release_all();self.receiving=false;self.machine.peer_leave(now);},
          _ if frame.message.channel()!=Channel::Input=>{
              if let Ok(out)=self.transfer.receive(generation,frame){self.transfer_output(out)} else {self.net.disconnect();}
          },
          _=>()
        }
      },
      _=>()
    }}
    while let Ok(e)=self.hook_events.try_recv() {match e {
      HookEvent::Input(InputEvent::Button{button,down})=>{
        if button<8 {if down {self.physical_buttons|=1<<button} else {self.physical_buttons&=!(1<<button)}}
        self.machine.set_physical_buttons(self.physical_buttons);
        if self.input_ready && self.connected.is_some() && !self.paused {
          self.hook_input(InputEvent::Button{button,down},now);
        }
      },
      HookEvent::Action(Action::Recapture)=>{self.release();self.machine.return_local(now);},
      HookEvent::Action(Action::Toggle)=>self.pause(!self.paused),
      HookEvent::SuppressedKey=>diagnostic_log("key not forwarded by local input policy"),
      HookEvent::Input(e) if self.input_ready && self.connected.is_some() && !self.paused=>{
        self.machine.set_physical_buttons(self.physical_buttons);
        self.hook_input(e,now)
      },
      _=>()
    }}
    if self.movement.as_ref().is_some_and(|(_,t)|now.saturating_sub(*t)>=self.coalesce_ms) {self.flush_move(now);}
    if self.receiving {self.diagnostics.sample_cursor(now);}
    if self.hooks.as_ref().is_some_and(|h|h.control().fault().is_some()) {self.release();self.net.disconnect();}
    if self.connected.is_some() {
      if let Ok(out)=self.transfer.poll_local(){self.transfer_output(out)}
      if self.pending_frames.is_empty() {if let Ok(Some(f))=self.transfer.next_frame(){self.pending_frames.push_back(f)}}
      while let Some(f)=self.pending_frames.front() {
        match self.net.send(f.message.clone(),f.blob.clone()) {
          Ok(())=>{self.pending_frames.pop_front();},
          Err(netclip_runtime::SendError::Full)=>break,
          Err(_)=>{self.pending_frames.clear();break}
        }
      }
    }
 }
}
static LOG:std::sync::OnceLock<std::sync::Mutex<(PathBuf,u64,u32,u8)>>=std::sync::OnceLock::new();
fn configure_log(base:&Path,c:&Config) {
    let path=netclip_core::config::resolve_log_path(base,&c.logging.file);
    let level=match c.logging.level.to_ascii_uppercase().as_str() {"DEBUG"|"TRACE"=>0,"INFO"=>1,"WARNING"|"WARN"=>2,"ERROR"=>3,_=>1};
    let _=LOG.set(std::sync::Mutex::new((path,c.logging.max_mb.saturating_mul(1024*1024),c.logging.backups,level)));
}
fn log(s:&str) {write_log(3,s)}
pub(crate) fn diagnostic_log(s:&str) {write_log(1,s)}
fn write_log(level:u8,s:&str) {
    let Some(state)=LOG.get() else{return};let (path,max,backups,minimum)=&*state.lock().unwrap();
    if level<*minimum {return}
    if *max>0 && std::fs::metadata(path).is_ok_and(|m|m.len()>=*max) {
        let numbered=|n:u32|PathBuf::from(format!("{}.{}",path.display(),n));
        if *backups>0 {
            let _=std::fs::remove_file(numbered(*backups));
            for n in (1..*backups).rev() {let _=std::fs::rename(numbered(n),numbered(n+1));}
            let _=std::fs::rename(path,numbered(1));
        } else {let _=std::fs::remove_file(path);}
    }
    if let Ok(mut f)=std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let time=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        let _=writeln!(f,"{time} {s}");
    }
}
fn diagnostics(c:&Config) {
    println!("配置有效。监听端口 {} / {} / {}，对端已{}配置。",c.network.listen_port,c.network.clip_port,c.network.file_port,if c.network.peer_ip.is_empty(){"未"}else{""});
    println!("管理员权限 {}，登录自启 {}。",elevated(),crate::startup::enabled().unwrap_or(false));
}
fn print_status()->io::Result<()> {
    use std::io::{BufRead,Read};
    let name=netclip_core::ipc::pipe_name()?;
    let mut pipe=match std::fs::OpenOptions::new().read(true).write(true).open(name) {
        Ok(p)=>p,Err(e) if e.kind()==io::ErrorKind::NotFound=>{println!("后台未运行");return Ok(())},Err(e)=>return Err(e)
    };
    pipe.write_all(&serde_json::to_vec(&UiCommand::GetStatus)?)?;pipe.write_all(b"\n")?;
    let mut line=String::new();
    std::io::BufReader::new(pipe).take(netclip_core::ipc::MAX_IPC_BYTES as u64).read_line(&mut line)?;
    match serde_json::from_str::<UiResponse>(&line)? {
        UiResponse::Status(s)=>println!("连接 {}，暂停 {}，管理员 {}，待确认 {}，传输中 {}",
            s.connected,s.paused,s.elevated,s.pending.len(),s.progress.len()),
        _=>return Err(io::Error::other("后台状态响应无效"))
    }
    Ok(())
}
pub fn run()->Result<(),Box<dyn std::error::Error>> {
    let args:Vec<_>=std::env::args().skip(1).collect();let has=|s:&str|args.iter().any(|a|a==s);
    let mut i=0;
    while i<args.len() {
        match args[i].as_str() {
            "--config"=>{i+=1;if i>=args.len(){return Err("缺少配置路径".into())}},
            "--hidden"|"--no-hooks"|"--help"|"--status"|"--check"|"--diagnostics"|"--selftest"|"--install"|"--uninstall"|"--gen-config"|"--clip-probe"|"--cleanup-staging"=>(),
            _=>return Err("未知参数，使用 --help 查看帮助".into())
        }
        i+=1;
    }
    if has("--help") {
        println!("netclip [--config PATH] [--hidden]\n--check  --diagnostics  --status  --selftest\n--gen-config  --install  --uninstall\n--clip-probe  --cleanup-staging");
        return Ok(())
    }
    if has("--status"){print_status()?;return Ok(())}
    if has("--install"){crate::startup::set(true)?;return Ok(())}
    if has("--uninstall"){crate::startup::set(false)?;return Ok(())}
    if has("--selftest"){
        use netclip_core::{auth,protocol::{Channel,Frame,Message}};
        let n=auth::nonce();assert!(auth::verify("test",&n,"test",Channel::Input,&auth::tag("test",&n,"test",Channel::Input)));
        let f=Frame{message:Message::Ping{sequence:1},blob:vec![]};Frame::decode(&f.encode()?)?;
        println!("认证与协议自检通过");return Ok(())
    }
    let path=config_path(&args);
    if has("--clip-probe") {
        for (name,size) in netclip_transfer::probe()? {println!("{name}: {size} bytes");}
        return Ok(())
    }
    if has("--cleanup-staging") {
        let file=ConfigFile::load(&path)?;file.config.validate()?;
        let c=&file.config.clipboard.files;
        if c.deliver!=netclip_core::config::FileDelivery::Clipboard {
            println!("当前使用文件夹交付，无剪贴板暂存目录需要清理");return Ok(())
        }
        let root=if !c.receive_dir.is_empty(){PathBuf::from(&c.receive_dir)}
            else {PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(||".".into())).join("netclip").join("staging")};
        let n=netclip_transfer::cleanup_staging(&root,Duration::from_secs(c.staging_ttl_min.saturating_mul(60)))?;
        println!("已清理 {n} 个过期暂存目录");return Ok(())
    }
    if has("--gen-config"){initial(&path)?;println!("配置已就绪");return Ok(())}
    if has("--check")||has("--diagnostics") {
        let f=ConfigFile::load(&path)?;f.config.validate()?;diagnostics(&f.config);return Ok(())
    }
    if has("--no-hooks") && !has("--config") {return Err("--no-hooks 需要显式 --config 路径".into())}
    let result=run_gui(path.clone(),has("--no-hooks"),has("--hidden"));
    if let Err(ref e)=result {show_startup_error(e.as_ref(), &path);}
    result
}
fn run_gui(path:PathBuf,no_hooks:bool,hidden:bool)->Result<(),Box<dyn std::error::Error>> {
    let path=if path.is_absolute(){path}else{std::env::current_dir()?.join(path)};
    if std::fs::OpenOptions::new().read(true).write(true).open(netclip_core::ipc::pipe_name()?).is_ok() {
        if !hidden {open_settings(&path)?;}return Ok(())
    }
    let first_run=!path.exists();
    let mut file=match initial(&path) {
        Ok(f)=>f,
        Err(e)=>return Err(e)
    };
    configure_log(path.parent().unwrap_or(Path::new(".")),&file.config);
    let base=path.parent().unwrap_or(Path::new("."));
    let mut comp=Components::start(file.config.clone(),false,no_hooks,base)?;
    let (commands,rx)=mpsc::channel::<(UiCommand,mpsc::SyncSender<UiResponse>)>();
    let control=ControlServer::start(move|cmd| {
        let updating_startup=matches!(&cmd,UiCommand::SetAutostart{..});
        let timeout=if updating_startup {180} else {10};
        let (tx,reply)=mpsc::sync_channel(1);
        if commands.send((cmd,tx)).is_err(){return UiResponse::Error{code:"stopped".into(),message:"后台已停止".into()}}
        reply.recv_timeout(Duration::from_secs(timeout)).unwrap_or_else(|_|UiResponse::Error{code:"timeout".into(),message:if updating_startup {"仍在等待授权或任务更新，请稍后查看状态"} else {"操作超时"}.into()})
    })?;
    let (tt,tr)=mpsc::channel();let tray=if file.config.ui.tray {Some(Tray::start(tt)?)}else{None};
    if first_run && !hidden && !no_hooks {let _=open_settings(&path);}
    let startup_busy=std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let start=Instant::now();let mut quit=false;let mut restart_elevated=false;let is_elevated=elevated();
    while !quit {
      let now=start.elapsed().as_millis() as u64;comp.step(now);
      if let Some(t)=tray.as_ref() {
          t.update(crate::tray::TrayStatus{paused:comp.paused,connected:comp.connected.is_some(),
              input_ready:comp.input_ready,remote:comp.machine.state==ControlState::Remote,
              receiving:comp.receiving,peer:comp.peer.clone()});
      }
      for notice in comp.notices.drain(..) {if file.config.ui.notify {if let Some(t)=tray.as_ref(){t.notify("Netclip",&notice);}}}
      while let Ok(a)=tr.try_recv() {match a {
        TrayAction::Settings=>{let _=open_settings(&path);},
        TrayAction::Toggle=>comp.pause(!comp.paused),
        TrayAction::Elevate=>{restart_elevated=true;quit=true;},
        TrayAction::Exit=>quit=true
      }}
      while let Ok((cmd,reply))=rx.try_recv() {
        let response=match cmd {
          UiCommand::GetStatus=>{let startup=crate::startup::enabled();UiResponse::Status(UiStatus{connected:comp.connected.is_some(),peer:comp.peer.clone(),paused:comp.paused,autostart_enabled:startup.as_ref().copied().unwrap_or(false),elevated:is_elevated,pending:comp.pending.clone(),progress:comp.progress.clone(),last_error:startup.err().map(|e|if e.kind()==io::ErrorKind::WouldBlock {e.to_string()} else {format!("读取开机启动设置失败：{e}")})})},
          UiCommand::GetConfig=>UiResponse::Config{toml:file.text(),revision:file.revision()},
          UiCommand::SetAutostart{enabled}=>{
              use std::sync::atomic::Ordering;
              if startup_busy.swap(true,Ordering::AcqRel) {
                  UiResponse::Error{code:"busy".into(),message:"登录任务正在更新".into()}
              } else {
                  let busy=startup_busy.clone();
                  let worker_reply=reply.clone();
                  match std::thread::Builder::new().name("startup-update".into()).spawn(move||{
                      let response=match crate::startup::set(enabled) {
                          Ok(())=>UiResponse::Ok,
                          Err(e)=>UiResponse::Error{code:"startup_failed".into(),message:format!("设置开机启动失败：{e}")}
                      };
                      busy.store(false,Ordering::Release);
                      let _=worker_reply.send(response);
                  }) {
                      Ok(_)=>continue,
                      Err(e)=>{
                          startup_busy.store(false,Ordering::Release);
                          UiResponse::Error{code:"startup_failed".into(),message:format!("无法启动登录任务工作线程：{e}")}
                      }
                  }
              }
          },
          UiCommand::SetPaused{paused}=>{comp.pause(paused);UiResponse::Ok},
          UiCommand::DecideTransfer{id,allow}=>{
              if !comp.pending.iter().any(|p|p.id==id) {UiResponse::Error{code:"not_found".into(),message:"传输已失效".into()}}
              else {match comp.transfer.decide(&id,allow) {Ok(out)=>{comp.transfer_output(out);comp.pending.retain(|p|p.id!=id);UiResponse::Ok},Err(_)=>UiResponse::Error{code:"busy".into(),message:"传输队列繁忙".into()}}}
          },
          UiCommand::CancelTransfer{id}=>match comp.transfer.cancel(&id) {
              Ok(())=>UiResponse::Ok,Err(_)=>UiResponse::Error{code:"busy".into(),message:"传输队列繁忙".into()}
          },
          UiCommand::SaveConfig{toml,revision}=>{
              // Validate before stopping active components.
              let parsed=Config::parse(&toml).ok().filter(|c|c.validate().is_ok());
              if parsed.is_none(){UiResponse::Error{code:"invalid".into(),message:"配置无效".into()}}
              else {let previous=file.text();match file.replace_text(&toml,&revision) {
                Ok(())=>{
                    let paused=comp.paused;comp.stop();
                    match Components::start(file.config.clone(),paused,no_hooks,base) {
                      Ok(new)=>{comp=new;UiResponse::Ok},
                      Err(_)=>{
                          log("配置应用失败");
                          let rev=file.revision();
                          let restored=file.replace_text(&previous,&rev).is_ok();
                          if restored {
                              match Components::start(file.config.clone(),paused,no_hooks,base) {
                                  Ok(old)=>comp=old,
                                  Err(_)=>quit=true
                              }
                          } else {quit=true}
                          UiResponse::Error{code:"apply_failed".into(),message:if restored {"配置应用失败，已恢复原配置"}else{"配置应用失败，恢复配置失败"}.into()}
                      }
                    }
                },
                Err(e)=>UiResponse::Error{code:if matches!(e,ConfigError::Conflict){"conflict"}else{"invalid"}.into(),message:e.to_string()}
              }}
          },
          UiCommand::Shutdown=>{quit=true;UiResponse::Ok}
        };let _=reply.send(response);
      }
      std::thread::sleep(Duration::from_millis(5));
    }
    comp.stop();drop(tray);drop(control);
    if restart_elevated {elevate(&path)?;}
    Ok(())
}






