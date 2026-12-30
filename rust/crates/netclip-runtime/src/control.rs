#[cfg(windows)]
mod win {
    use netclip_core::ipc::{self,UiCommand,UiResponse};
    use std::{io,ptr,sync::{Arc,mpsc}};
    use tokio::{net::windows::named_pipe::{ServerOptions,NamedPipeServer},io::{AsyncBufReadExt,AsyncWriteExt,BufReader},time::{timeout,Duration}};
    use tokio_util::sync::CancellationToken;
    use windows_sys::Win32::{Foundation::LocalFree,Security::{SECURITY_ATTRIBUTES,PSECURITY_DESCRIPTOR,Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW}};
    pub struct ControlServer {cancel:CancellationToken,thread:Option<std::thread::JoinHandle<()>>}
    impl ControlServer {
        pub fn start(handler:impl Fn(UiCommand)->UiResponse+Send+Sync+'static)->io::Result<Self> {
            let name=ipc::pipe_name()?;let sid=ipc::user_sid()?;
            Self::start_named(name,sid,handler)
        }
        fn start_named(name:String,sid:String,handler:impl Fn(UiCommand)->UiResponse+Send+Sync+'static)->io::Result<Self> {
            let cancel=CancellationToken::new();let ct=cancel.clone();
            let (ready,rx)=mpsc::sync_channel(1);let handler=Arc::new(handler);
            let thread=std::thread::spawn(move|| {
                let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                rt.block_on(async move {
                    let mut pipe=match create(&name,&sid,true) {Ok(p)=>{let _=ready.send(Ok(()));p},Err(e)=>{let _=ready.send(Err(e));return}};
                    loop {
                        tokio::select! {_=ct.cancelled()=>break, r=pipe.connect()=>if r.is_err(){break}}
                        let next=match create(&name,&sid,false){Ok(p)=>p,Err(_)=>break};
                        let connected=std::mem::replace(&mut pipe,next);let h=handler.clone();
                        tokio::spawn(async move {let _=timeout(Duration::from_secs(190),serve(connected,h)).await;});
                    }
                });
            });
            rx.recv().map_err(|_|io::Error::other("pipe startup failed"))??;Ok(Self{cancel,thread:Some(thread)})
        }
        pub fn stop(&self){self.cancel.cancel()}
    }
    impl Drop for ControlServer {fn drop(&mut self){self.cancel.cancel();if let Some(t)=self.thread.take(){let _=t.join();}}}
    fn create(name:&str,sid:&str,first:bool)->io::Result<NamedPipeServer> {
        let sddl:Vec<u16>=format!("D:P(A;;GA;;;{sid})S:(ML;;NW;;;ME)").encode_utf16().chain(Some(0)).collect();
        unsafe {
            let mut sd:PSECURITY_DESCRIPTOR=ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(),1,&mut sd,ptr::null_mut())==0 {return Err(io::Error::last_os_error())}
            let mut attrs=SECURITY_ATTRIBUTES{nLength:std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,lpSecurityDescriptor:sd,bInheritHandle:0};
            let result=ServerOptions::new().first_pipe_instance(first).reject_remote_clients(true)
                .create_with_security_attributes_raw(name,(&mut attrs as *mut SECURITY_ATTRIBUTES).cast());
            LocalFree(sd);result
        }
    }
    async fn serve(pipe:NamedPipeServer,h:Arc<dyn Fn(UiCommand)->UiResponse+Send+Sync>)->io::Result<()> {
        let mut reader=BufReader::new(pipe);
        let mut line=Vec::new();
        use tokio::io::AsyncReadExt;
        (&mut reader).take((ipc::MAX_IPC_BYTES+1) as u64).read_until(b'\n',&mut line).await?;
        if line.len()>ipc::MAX_IPC_BYTES || line.last()!=Some(&b'\n'){return Err(io::Error::new(io::ErrorKind::InvalidData,"invalid request length"))}
        let response=match serde_json::from_slice::<UiCommand>(&line) {
            Ok(cmd)=>tokio::task::spawn_blocking(move||h(cmd)).await.map_err(io::Error::other)?,
            Err(_)=>UiResponse::Error{code:"invalid_request".into(),message:"Invalid request".into()}
        };
        let mut bytes=serde_json::to_vec(&response)?;bytes.push(b'\n');
        if bytes.len()>ipc::MAX_IPC_BYTES {return Err(io::Error::new(io::ErrorKind::InvalidData,"response too large"))}
        reader.get_mut().write_all(&bytes).await?;reader.get_mut().flush().await
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::{BufRead,Write};
        use netclip_core::config::ConfigFile;
        #[test]
        fn current_user_pipe_save_and_conflict() {
            let dir=tempfile::tempdir().unwrap();let path=dir.path().join("config.toml");
            std::fs::write(&path,"[security]\npsk='test'\n").unwrap();
            let file=std::sync::Mutex::new(ConfigFile::load(path).unwrap());
            let name=format!("{}-test-{}",ipc::pipe_name().unwrap(),std::process::id());
            let server=ControlServer::start_named(name.clone(),ipc::user_sid().unwrap(),move|cmd| {
                let mut f=file.lock().unwrap();
                match cmd {
                    UiCommand::GetConfig=>UiResponse::Config{toml:f.text(),revision:f.revision()},
                    UiCommand::SaveConfig{toml,revision}=>match f.replace_text(&toml,&revision) {
                        Ok(())=>UiResponse::Ok,Err(_)=>UiResponse::Error{code:"conflict".into(),message:"conflict".into()}
                    },
                    _=>UiResponse::Ok
                }
            }).unwrap();
            let call=|cmd:UiCommand| {
                let mut pipe=std::fs::OpenOptions::new().read(true).write(true).open(&name).unwrap();
                let mut data=serde_json::to_vec(&cmd).unwrap();data.push(b'\n');pipe.write_all(&data).unwrap();
                let mut line=String::new();std::io::BufReader::new(pipe).read_line(&mut line).unwrap();
                serde_json::from_str::<UiResponse>(&line).unwrap()
            };
            let UiResponse::Config{revision,..}=call(UiCommand::GetConfig) else {panic!("config response")};
            let text="# changed\n[security]\npsk='test'\n".to_owned();
            assert!(matches!(call(UiCommand::SaveConfig{toml:text.clone(),revision:revision.clone()}),UiResponse::Ok));
            assert!(matches!(call(UiCommand::SaveConfig{toml:text,revision}),UiResponse::Error{..}));
            drop(server);
        }
    }
}
#[cfg(windows)]
pub use win::ControlServer;
