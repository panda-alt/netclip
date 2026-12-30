use netclip_core::{auth,geometry::{Rect,SharedBand,Direction},protocol::{self,Channel,Frame,Hello,Message,Generation},config::Config};
use std::{sync::{Arc,Mutex,atomic::{AtomicBool,Ordering},mpsc as stdm},collections::HashMap,time::Duration};
use tokio::{net::{TcpListener,TcpStream},io::{AsyncReadExt,AsyncWriteExt},sync::mpsc,time::{self,Instant}};
use tokio_util::sync::CancellationToken;
use thiserror::Error;
pub mod control;

#[derive(Debug)]
pub enum RuntimeEvent {
    Connected{generation:Generation,peer:String,screen:Rect,band:SharedBand,direction:Direction},
    Disconnected{generation:Generation,reason:String},
    Received{generation:Generation,frame:Frame},
    Status(String)
}
#[derive(Debug,Error)]
pub enum SendError {
    #[error("not connected")] Disconnected,
    #[error("outbound queue full")] Full,
    #[error("outbound queue closed")] Closed
}
type Writers=[mpsc::Sender<Frame>;3];
#[derive(Clone)]
pub struct RuntimeHandle {gate:Arc<Mutex<Option<(Generation,Writers)>>>, cancel:CancellationToken, abort:Arc<AtomicBool>, thread:Arc<Mutex<Option<std::thread::JoinHandle<()>>>>}
impl RuntimeHandle {
    pub fn send(&self,message:Message,blob:Vec<u8>)->Result<(),SendError> {
        let gate=self.gate.lock().unwrap();let (_,writers)=gate.as_ref().ok_or(SendError::Disconnected)?;
        let i=index(message.channel());
        writers[i].try_send(Frame{message,blob}).map_err(|e|match e {mpsc::error::TrySendError::Full(_)=>SendError::Full,mpsc::error::TrySendError::Closed(_)=>SendError::Closed})
    }
    pub fn disconnect(&self){self.abort.store(true,Ordering::Release)}
    pub fn shutdown(&self){self.cancel.cancel();if let Some(t)=self.thread.lock().unwrap().take(){let _=t.join();}}
}
impl Drop for RuntimeHandle {
    fn drop(&mut self) {if Arc::strong_count(&self.thread)==1 {self.shutdown();}}
}
pub struct Runtime;
impl Runtime {
    pub fn start(config:Config)->std::io::Result<(RuntimeHandle,stdm::Receiver<RuntimeEvent>)> {
        config.validate().map_err(|e|std::io::Error::new(std::io::ErrorKind::InvalidInput,e))?;
        let (events,rx)=stdm::channel();let (ready,rr)=stdm::sync_channel(1);
        let cancel=CancellationToken::new();let gate=Arc::new(Mutex::new(None));
        let abort=Arc::new(AtomicBool::new(false));let a=abort.clone();let thread_gate=gate.clone();let thread_cancel=cancel.clone();
        let thread=std::thread::spawn(move||{
            let rt=tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
            rt.block_on(async move {
                let n=&config.network;
                let listeners=async {
                    Ok::<_,std::io::Error>([
                        TcpListener::bind((n.listen_host.as_str(),n.listen_port)).await.map_err(|e|netclip_core::startup_error::bind_error(n.listen_port,"输入",e))?,
                        TcpListener::bind((n.listen_host.as_str(),n.clip_port)).await.map_err(|e|netclip_core::startup_error::bind_error(n.clip_port,"剪贴板",e))?,
                        TcpListener::bind((n.listen_host.as_str(),n.file_port)).await.map_err(|e|netclip_core::startup_error::bind_error(n.file_port,"文件",e))?])
                }.await;
                match listeners {Ok(ls)=>{let _=ready.send(Ok(()));supervise(config,ls,thread_gate,thread_cancel,events,a).await},Err(e)=>{let _=ready.send(Err(e));}}
            });
        });
        rr.recv().map_err(|_|std::io::Error::other("runtime startup failed"))??;
        Ok((RuntimeHandle{gate,cancel,abort,thread:Arc::new(Mutex::new(Some(thread)))},rx))
    }
}
fn index(c:Channel)->usize {match c {Channel::Input=>0,Channel::Clipboard=>1,Channel::File=>2}}
fn channel(i:usize)->Channel {[Channel::Input,Channel::Clipboard,Channel::File][i]}
async fn read_frame(s:&mut TcpStream)->Result<Frame,String> {
    let mut h=[0;protocol::HEADER_SIZE];s.read_exact(&mut h).await.map_err(|e|e.to_string())?;
    let (j,b)=protocol::frame_lengths(&h).map_err(|e|e.to_string())?;
    if j>8192 || b!=0 {return Err("oversized handshake".into())}
    let mut raw=Vec::with_capacity(h.len()+j+b);raw.extend_from_slice(&h);raw.resize(h.len()+j+b,0);
    s.read_exact(&mut raw[h.len()..]).await.map_err(|e|e.to_string())?;
    Frame::decode(&raw).map_err(|e|e.to_string())
}
async fn write_frame(s:&mut TcpStream,f:Frame)->Result<(),String> {
    let bytes=f.encode().map_err(|e|e.to_string())?;s.write_all(&bytes).await.map_err(|e|e.to_string())
}
fn local_name(c:&Config)->String {
    if !c.device.name.is_empty(){return c.device.name.clone()}
    std::env::var("COMPUTERNAME").or_else(|_|std::env::var("HOSTNAME")).unwrap_or_else(|_|"netclip-host".into())
}
fn hello(c:&Config,ch:Channel,session:&str)->(Hello,[u8;16]) {
    let n=auth::nonce();let name=local_name(c);
    let signed=format!("{name}\0{session}");
    let h=Hello{session:session.into(),version:protocol::VERSION,name,nonce:protocol::hex(&n),
        tag:auth::tag(&c.security.psk,&n,&signed,ch),channel:ch,
        direction:c.layout.peer_position,screen:c.layout.local_screen.unwrap_or(Rect::from([0,0,1920,1080])),band:c.layout.shared_band.unwrap_or_default()};
    (h,n)
}
fn validate(c:&Config,h:&Hello,ch:Channel)->Result<[u8;16],String> {
    if h.version!=protocol::VERSION || h.channel!=ch || h.name.is_empty() || h.name.len()>256 ||
       h.name==local_name(c) || auth::decode_nonce(&h.session).is_none() || !h.screen.valid() || !h.band.valid(){return Err("invalid hello".into())}
    let n=auth::decode_nonce(&h.nonce).ok_or("invalid nonce")?;
    if !auth::verify(&c.security.psk,&n,&format!("{}\0{}",h.name,h.session),ch,&h.tag){return Err("authentication failed".into())}
    Ok(n)
}
async fn handshake(mut s:TcpStream,c:Config,ch:Channel,session:Option<String>)->Result<(TcpStream,Hello,String),String> {
    let timeout=Duration::from_secs_f64(c.network.connect_timeout_sec);
    time::timeout(timeout,async {
        s.set_nodelay(c.network.nodelay).map_err(|e|e.to_string())?;
        socket2::SockRef::from(&s).set_keepalive(c.network.tcp_keepalive).map_err(|e|e.to_string())?;
        let (ours,local_nonce,peer)=if let Some(id)=session.as_ref() {
            let (h,n)=hello(&c,ch,id);write_frame(&mut s,Frame{message:Message::Hello(h.clone()),blob:vec![]}).await?;
            let p=match read_frame(&mut s).await?.message {Message::Hello(p)=>p,_=>return Err("expected hello".into())};
            (h,n,p)
        } else {
            let p=match read_frame(&mut s).await?.message {Message::Hello(p)=>p,_=>return Err("expected hello".into())};
            validate(&c,&p,ch)?;
            let (h,n)=hello(&c,ch,&p.session);write_frame(&mut s,Frame{message:Message::Hello(h.clone()),blob:vec![]}).await?;(h,n,p)
        };
        if session.as_ref().is_some_and(|id|id!=&peer.session){return Err("session mismatch".into())}
        let peer_nonce=validate(&c,&peer,ch)?;
        let tag=auth::tag(&c.security.psk,&peer_nonce,&format!("{}\0{}",ours.name,peer.session),ch);
        write_frame(&mut s,Frame{message:Message::HelloAck{tag},blob:vec![]}).await?;
        let tag=match read_frame(&mut s).await?.message {Message::HelloAck{tag}=>tag,_=>return Err("expected proof".into())};
        if !auth::verify(&c.security.psk,&local_nonce,&format!("{}\0{}",peer.name,peer.session),ch,&tag){return Err("invalid proof".into())}
        let rank=if session.is_some(){ours.name}else{peer.name.clone()};
        Ok((s,peer,rank))
    }).await.map_err(|_|"handshake timeout".to_owned())?
}


enum Internal {
    Socket{stream:TcpStream,hello:Hello,rank:String,ch:Channel},
    DialDone, Lost{generation:Generation,reason:String},
    Data{generation:Generation,ch:Channel,frame:Frame}
}
struct Candidate {hello:Hello,rank:String,sockets:[Option<TcpStream>;3],created:Instant}
struct Active {generation:Generation,rank:(String,String),cancel:CancellationToken,last_seen:Instant,writers:Writers}
async fn supervise(c:Config,ls:[TcpListener;3],gate:Arc<Mutex<Option<(Generation,Writers)>>>,cancel:CancellationToken,events:stdm::Sender<RuntimeEvent>,abort:Arc<AtomicBool>) {
    let (tx,mut rx)=mpsc::channel::<Internal>(512);
    let handshakes=Arc::new(tokio::sync::Semaphore::new(32));
    let mut candidates:HashMap<String,Candidate>=HashMap::new();
    let mut active:Option<Active>=None;let mut generation=0u64;let mut dialing=false;
    let mut tick=time::interval(Duration::from_millis(250));
    let mut last_dial=Instant::now()-Duration::from_secs_f64(c.network.reconnect_interval_sec);
    let mut last_ping=Instant::now();let mut seq=0;
    loop {
        tokio::select! {
            _=cancel.cancelled()=>break,
            a=ls[0].accept()=>{if let Ok((s,_))=a {if let Ok(p)=handshakes.clone().try_acquire_owned(){accept_socket(s,c.clone(),Channel::Input,tx.clone(),p);}}},
            a=ls[1].accept()=>{if let Ok((s,_))=a {if let Ok(p)=handshakes.clone().try_acquire_owned(){accept_socket(s,c.clone(),Channel::Clipboard,tx.clone(),p);}}},
            a=ls[2].accept()=>{if let Ok((s,_))=a {if let Ok(p)=handshakes.clone().try_acquire_owned(){accept_socket(s,c.clone(),Channel::File,tx.clone(),p);}}},
            _=tick.tick()=>{
                let now=Instant::now();
                if abort.swap(false,Ordering::AcqRel) {disconnect(&mut active,&gate,&events,"local session reset".into());}
                candidates.retain(|_,v|now.duration_since(v.created)<Duration::from_secs_f64(c.network.connect_timeout_sec*3.));
                if active.is_some() && now.duration_since(last_ping)>=Duration::from_secs_f64(c.network.heartbeat_sec) {
                    last_ping=now;seq+=1;
                    if let Some(a)=active.as_ref() {let _=a.writers[0].try_send(Frame{message:Message::Ping{sequence:seq},blob:vec![]});}
                }
                if active.as_ref().is_some_and(|a|now.duration_since(a.last_seen)>Duration::from_secs_f64(c.network.timeout_sec)) {
                    disconnect(&mut active,&gate,&events,"heartbeat timeout".into());
                }
                if active.is_none() && !dialing && !c.network.peer_ip.is_empty() &&
                    now.duration_since(last_dial)>=Duration::from_secs_f64(c.network.reconnect_interval_sec) {
                    dialing=true;last_dial=now;dial(c.clone(),tx.clone());
                }
            },
            msg=rx.recv()=>match msg {
                Some(Internal::DialDone)=>dialing=false,
                Some(Internal::Lost{generation:g,reason})=>{
                    if active.as_ref().is_some_and(|a|a.generation==g) {disconnect(&mut active,&gate,&events,reason);}
                },
                Some(Internal::Data{generation:g,ch,frame})=>{
                    if let Some(a)=active.as_mut().filter(|a|a.generation==g) {
                        if frame.message.channel()!=ch {disconnect(&mut active,&gate,&events,"wrong channel".into());continue}
                        a.last_seen=Instant::now();
                        match frame.message {
                            Message::Ping{sequence}=>{let _=a.writers[0].try_send(Frame{message:Message::Pong{sequence},blob:vec![]});},
                            Message::Pong{..}=>{},
                            Message::Hello(_)|Message::HelloAck{..}|Message::HelloReject{..}=>{disconnect(&mut active,&gate,&events,"unexpected handshake".into());},
                            Message::Bye=>disconnect(&mut active,&gate,&events,"peer closed".into()),
                            _=>{let _=events.send(RuntimeEvent::Received{generation:g,frame});}
                        }
                    }
                },
                Some(Internal::Socket{stream,hello,rank,ch})=>{
                    let id=hello.session.clone();
                    if candidates.len()>=32 && !candidates.contains_key(&id) {continue}
                    let entry=candidates.entry(id.clone()).or_insert_with(||Candidate{hello:hello.clone(),rank:rank.clone(),sockets:[None,None,None],created:Instant::now()});
                    if entry.hello.name!=hello.name || entry.rank!=rank {continue}
                    entry.sockets[index(ch)]=Some(stream);
                    if entry.sockets.iter().all(Option::is_some) {
                        let candidate=candidates.remove(&id).unwrap();
                        let rank=(candidate.rank.clone(),id);
                        if active.as_ref().is_some_and(|a|a.rank<=rank) {continue}
                        disconnect(&mut active,&gate,&events,"connection replaced".into());
                        generation=generation.wrapping_add(1).max(1);
                        let token=cancel.child_token();
                        let writers=start_session(candidate.sockets.map(Option::unwrap),generation,token.clone(),tx.clone(),c.network.input_queue_max);
                        *gate.lock().unwrap()=Some((generation,writers.clone()));
                        last_ping=Instant::now();
                        active=Some(Active{generation,rank,cancel:token,last_seen:Instant::now(),writers});
                        let _=events.send(RuntimeEvent::Connected{generation,peer:candidate.hello.name,screen:candidate.hello.screen,band:candidate.hello.band,direction:candidate.hello.direction});
                    }
                },
                None=>break
            }
        }
    }
    disconnect(&mut active,&gate,&events,"shutdown".into());
}
fn disconnect(active:&mut Option<Active>,gate:&Arc<Mutex<Option<(Generation,Writers)>>>,events:&stdm::Sender<RuntimeEvent>,reason:String) {
    if let Some(a)=active.take() {
        *gate.lock().unwrap()=None;a.cancel.cancel();
        let _=events.send(RuntimeEvent::Disconnected{generation:a.generation,reason});
    }
}
fn accept_socket(s:TcpStream,c:Config,ch:Channel,tx:mpsc::Sender<Internal>,permit:tokio::sync::OwnedSemaphorePermit) {
    tokio::spawn(async move {
        let _permit=permit;
        if let Ok((stream,hello,rank))=handshake(s,c,ch,None).await {
            let _=tx.send(Internal::Socket{stream,hello,rank,ch}).await;
        }
    });
}
fn dial(c:Config,tx:mpsc::Sender<Internal>) {
    tokio::spawn(async move {
        let id=protocol::hex(&auth::nonce());
        for (ch,port) in [(Channel::Input,c.network.peer_port),(Channel::Clipboard,c.network.peer_port+1),(Channel::File,c.network.peer_port+2)] {
            let stream=time::timeout(Duration::from_secs_f64(c.network.connect_timeout_sec),TcpStream::connect((c.network.peer_ip.as_str(),port))).await;
            let Ok(Ok(s))=stream else {break};
            let Ok((stream,hello,rank))=handshake(s,c.clone(),ch,Some(id.clone())).await else {break};
            if tx.send(Internal::Socket{stream,hello,rank,ch}).await.is_err(){return}
        }
        let _=tx.send(Internal::DialDone).await;
    });
}
fn start_session(streams:[TcpStream;3],g:Generation,cancel:CancellationToken,tx:mpsc::Sender<Internal>,capacity:usize)->Writers {
    let mut writers=Vec::new();
    for (i,s) in streams.into_iter().enumerate() {
        let ch=channel(i);let (mut r,mut w)=s.into_split();
        let (out,mut queue)=mpsc::channel::<Frame>(capacity.max(1));writers.push(out);
        let ct=cancel.clone();let t=tx.clone();
        tokio::spawn(async move {
            let result:Result<(),String>=tokio::select! {
                _=ct.cancelled()=>return,
                x=async {
                    loop {
                        let mut h=[0;protocol::HEADER_SIZE];r.read_exact(&mut h).await.map_err(|e|e.to_string())?;
                        let (j,b)=protocol::frame_lengths(&h).map_err(|e|e.to_string())?;
                        let mut raw=Vec::with_capacity(h.len()+j+b);raw.extend_from_slice(&h);raw.resize(h.len()+j+b,0);
                        r.read_exact(&mut raw[h.len()..]).await.map_err(|e|e.to_string())?;
                        let frame=Frame::decode(&raw).map_err(|e|e.to_string())?;
                        t.send(Internal::Data{generation:g,ch,frame}).await.map_err(|e|e.to_string())?;
                    }
                    #[allow(unreachable_code)] Ok(())
                }=>x
            };
            if let Err(reason)=result {let _=t.send(Internal::Lost{generation:g,reason}).await;}
        });
        let ct=cancel.clone();let t=tx.clone();
        tokio::spawn(async move {
            let result:Result<(),String>=tokio::select! {
                _=ct.cancelled()=>return,
                x=async {
                    while let Some(f)=queue.recv().await {
                        let bytes=f.encode().map_err(|e|e.to_string())?;
                        w.write_all(&bytes).await.map_err(|e|e.to_string())?;
                    }
                    Ok(())
                }=>x
            };
            if let Err(reason)=result {let _=t.send(Internal::Lost{generation:g,reason}).await;}
        });
    }
    writers.try_into().ok().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ports()->[u16;3] {
        loop {
            let first=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let p=first.local_addr().unwrap().port();
            if p>65533 {continue}
            if let (Ok(b),Ok(c))=(std::net::TcpListener::bind(("127.0.0.1",p+1)),std::net::TcpListener::bind(("127.0.0.1",p+2))) {
                drop((first,b,c));return [p,p+1,p+2]
            }
        }
    }
    fn config(name:&str,local:[u16;3],peer:u16)->Config {
        let mut c=Config::default();c.device.name=name.into();c.security.psk="isolated-test-key".into();
        c.network.listen_host="127.0.0.1".into();c.network.listen_port=local[0];c.network.clip_port=local[1];c.network.file_port=local[2];
        c.network.peer_ip="127.0.0.1".into();c.network.peer_port=peer;
        c.network.heartbeat_sec=0.3;c.network.timeout_sec=2.;c.network.reconnect_interval_sec=0.3;c.network.connect_timeout_sec=1.;c
    }
    fn wait_connected(rx:&stdm::Receiver<RuntimeEvent>)->Generation {
        let end=std::time::Instant::now()+Duration::from_secs(12);
        loop {
            let event=rx.recv_timeout(end.saturating_duration_since(std::time::Instant::now())).expect("connection timeout");
            if let RuntimeEvent::Connected{generation,..}=event{return generation}
        }
    }
    #[test]
    fn loopback_three_channels_and_reconnect() {
        let a=ports();let mut b=ports();while b.iter().any(|p|a.contains(p)){b=ports()}
        let (ha,ra)=Runtime::start(config("A",a,b[0])).unwrap();
        let (hb,rb)=Runtime::start(config("B",b,a[0])).unwrap();
        let ga=wait_connected(&ra);let _=wait_connected(&rb);
        for (message,blob) in [
            (Message::Enter{ratio:0.5},vec![]),
            (Message::ClipChunk{id:"clip".into(),index:0,offset:0},vec![1,2]),
            (Message::FileChunk{id:"file".into(),index:0,offset:0},vec![3,4])
        ] {ha.send(message,blob).unwrap();}
        let mut channels=Vec::new();
        while channels.len()<3 {
            if let RuntimeEvent::Received{frame,..}=rb.recv_timeout(Duration::from_secs(5)).unwrap(){channels.push(frame.message.channel())}
        }
        assert!(channels.contains(&Channel::Input)&&channels.contains(&Channel::Clipboard)&&channels.contains(&Channel::File));
        hb.shutdown();
        let end=std::time::Instant::now()+Duration::from_secs(5);
        loop {if let RuntimeEvent::Disconnected{..}=ra.recv_timeout(end.saturating_duration_since(std::time::Instant::now())).unwrap(){break}}
        assert!(matches!(ha.send(Message::ReleaseAll,vec![]),Err(SendError::Disconnected)));
        std::thread::sleep(Duration::from_millis(300));
        let (hb2,rb2)=Runtime::start(config("B",b,a[0])).unwrap();
        let ga2=wait_connected(&ra);let _=wait_connected(&rb2);assert!(ga2>ga);
        ha.shutdown();hb2.shutdown();
    }
}



