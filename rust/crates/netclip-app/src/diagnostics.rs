use netclip_core::{config::Config,input::InputEvent};
use std::{io::Write,path::PathBuf};
pub struct Diagnostics {
    file:Option<std::fs::File>, every:u32, count:u32, chain:u32,
    sample_ms:u64,last_sample:u64
}
impl Diagnostics {
    pub fn new(c:&Config,base:&std::path::Path)->Self {
        let d=&c.debug;
        let path=if d.mouse_file.is_empty(){base.join("netclip-mouse.csv")}else {
            let p=PathBuf::from(&d.mouse_file);if p.is_absolute(){p}else{base.join(p)}
        };
        let file=if d.mouse {
            std::fs::OpenOptions::new().create(true).append(true).open(path).ok().map(|mut f|{
                if f.metadata().is_ok_and(|m|m.len()==0){let _=writeln!(f,"time_ms,stage,x,y,dx,dy");}f
            })
        }else{None};
        Self{file,every:d.mouse_sample_every.max(1),count:0,chain:d.chain_lines,sample_ms:d.client_sample_ms,last_sample:0}
    }
    pub fn event(&mut self,now:u64,stage:&str,e:InputEvent) {
        if self.chain>0 {
            self.chain-=1;
            let kind=match e {InputEvent::Move{..}=>"move",InputEvent::Button{..}=>"button",InputEvent::Wheel{..}=>"wheel",InputEvent::Key{..}=>"key"};
            crate::app::diagnostic_log(&format!("chain {stage} {kind}"));
        }
        if let InputEvent::Move{x,y,dx,dy}=e {
            if self.file.is_some() {
                self.count=self.count.wrapping_add(1);
                if self.count%self.every==0 {
                    if let Some(f)=self.file.as_mut(){let _=writeln!(f,"{now},{stage},{x},{y},{dx},{dy}");}
                }
            }
        }
    }
    pub fn sample_cursor(&mut self,now:u64) {
        if self.file.is_none() || self.sample_ms==0 || now.saturating_sub(self.last_sample)<self.sample_ms {return}
        self.last_sample=now;
        if let Ok((x,y))=netclip_input::cursor_position(){if let Some(f)=self.file.as_mut(){let _=writeln!(f,"{now},cursor,{x},{y},0,0");}}
    }
}
