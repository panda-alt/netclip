use serde::{Serialize,Deserialize};
use std::collections::VecDeque;
use crate::geometry::{Direction,ScreenLayout};
#[derive(Debug,Clone,Copy,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case")]
pub enum InputEvent {
    Move{x:i32,y:i32,dx:i32,dy:i32}, Button{button:u8,down:bool},
    Wheel{delta:i32,horizontal:bool}, Key{vk:u16,scan:u16,extended:bool,down:bool}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Default)]
pub enum ControlState {#[default] Local, Remote, Paused}
#[derive(Debug,Clone,Copy,PartialEq)]
pub enum ControlAction {Enter{ratio:f64}, Leave, ReleaseAll, Forward(InputEvent), Warp{x:i32,y:i32}}
pub struct ControlMachine {
    pub state:ControlState, pub layout:ScreenLayout, pub share_mouse:bool, pub share_keyboard:bool,
    pub lock_on_drag:bool, buttons:u8, last_switch_ms:Option<u64>, pub cooldown_ms:u64, pub arm_delay_ms:u64,
    pub edge_band_px:u32,
    pub alignment:crate::geometry::Alignment,
    local_cursor:Option<(i32,i32)>, peer_cursor:Option<(i32,i32)>, left_entry:bool, outward:u32
}
impl ControlMachine {
    /// Synchronize the virtual local cursor after an injected absolute move.
    pub fn note_absolute_position(&mut self,x:i32,y:i32) {self.local_cursor=Some((x,y));}
    pub fn set_physical_buttons(&mut self,buttons:u8) {self.buttons=buttons;}
    pub fn new(layout:ScreenLayout)->Self {Self{state:ControlState::Local,layout,share_mouse:true,share_keyboard:true,lock_on_drag:true,buttons:0,last_switch_ms:None,cooldown_ms:500,arm_delay_ms:600,edge_band_px:2,alignment:Default::default(),local_cursor:None,peer_cursor:None,left_entry:false,outward:0}}
    pub fn pause(&mut self)->Vec<ControlAction> {self.local_cursor=None;self.peer_cursor=None;let was=self.state==ControlState::Remote; self.state=ControlState::Paused; self.buttons=0; if was {vec![ControlAction::ReleaseAll,ControlAction::Leave]} else {vec![]}}
    pub fn resume(&mut self) {self.local_cursor=None;self.peer_cursor=None;self.state=ControlState::Local}
    pub fn disconnect(&mut self)->Vec<ControlAction> {self.local_cursor=None;self.peer_cursor=None;let was=self.state==ControlState::Remote; if self.state!=ControlState::Paused {self.state=ControlState::Local} self.buttons=0; self.last_switch_ms=None; if was {vec![ControlAction::ReleaseAll]} else {vec![]}}
    pub fn peer_enter(&mut self,now_ms:u64)->bool {
        if self.state!=ControlState::Local || self.last_switch_ms.is_some_and(|t|now_ms.saturating_sub(t)<self.cooldown_ms){return false}
        self.last_switch_ms=Some(now_ms); true
    }
    pub fn peer_leave(&mut self,now_ms:u64) {self.last_switch_ms=Some(now_ms)}
    pub fn process(&mut self,event:InputEvent,now_ms:u64)->Vec<ControlAction> {
        if let InputEvent::Button{button,down}=event {if button<8 {if down {self.buttons|=1<<button} else {self.buttons&=!(1<<button)}}}
        if self.state==ControlState::Paused {return vec![]}
        if self.state==ControlState::Local {
            if let InputEvent::Move{x,y,dx,dy}=event {
                let r=self.layout.local;
                if !r.valid() {return vec![]}
                let (px,py)=self.local_cursor.unwrap_or((x.saturating_sub(dx),y.saturating_sub(dy)));
                let (x,y)=(px.saturating_add(dx),py.saturating_add(dy));
                // Clamp after every blocked/non-crossing frame so a later
                // movement can still cross the shared edge.
                self.local_cursor=Some(r.clamp(x,y));
                let outward=match self.layout.direction {Direction::Right=>dx>0,Direction::Left=>dx<0,Direction::Down=>dy>0,Direction::Up=>dy<0};
                let (x,y)=if r.valid() && outward {match self.layout.direction {
                    Direction::Right|Direction::Left=>(x.clamp(r.x,r.x+r.w-1),y),
                    Direction::Up|Direction::Down=>(x,y.clamp(r.y,r.y+r.h-1))
                }} else {return vec![]};
                if self.share_mouse && (!self.lock_on_drag||self.buttons==0) &&
                   self.last_switch_ms.is_none_or(|t|now_ms.saturating_sub(t)>=self.cooldown_ms.max(self.arm_delay_ms)) {
                    if let Some(ratio)=self.layout.crossing_ratio_aligned(x,y,self.edge_band_px,self.alignment) {
                        self.state=ControlState::Remote; self.last_switch_ms=Some(now_ms);
                        let peer_band=self.layout.shared_spans(self.alignment).map(|(_,p)|p).unwrap_or(self.layout.peer_band);
                        self.peer_cursor=Some(ScreenLayout::entry(self.layout.peer,self.layout.direction.opposite(),peer_band,ratio,self.layout.inset));
                        self.left_entry=false; self.outward=0;
                        return vec![ControlAction::Enter{ratio}]
                    }
                }
            }
            return vec![]
        }
        if let InputEvent::Move{dx,dy,..}=event {
            if !self.share_mouse {return vec![]}
            let r=self.layout.peer;
            if !r.valid() {return self.return_local(now_ms)}
            let (x,y)=self.peer_cursor.unwrap_or((r.x+r.w/2,r.y+r.h/2));
            let (nx,ny)=r.clamp(x.saturating_add(dx),y.saturating_add(dy));
            self.peer_cursor=Some((nx,ny));
            let (depth,delta)=match self.layout.direction {
                Direction::Right=>(nx-r.x,dx.saturating_neg()),
                Direction::Left=>(r.x+r.w-1-nx,dx),
                Direction::Down=>(ny-r.y,dy.saturating_neg()),
                Direction::Up=>(r.y+r.h-1-ny,dy)
            };
            if depth>32 {self.left_entry=true;}
            if depth==0 && delta>0 {self.outward=self.outward.saturating_add(delta as u32)} else {self.outward=0}
            let armed=self.last_switch_ms.is_none_or(|t|now_ms.saturating_sub(t)>=self.arm_delay_ms);
            if armed && depth==0 && delta>0 && (self.left_entry || self.outward>=12) {
                let Some((local_band,peer_band))=self.layout.shared_spans(self.alignment) else {return self.return_local(now_ms)};
                let full=if self.layout.direction.horizontal() {(ny-r.y) as f64 / r.h as f64} else {(nx-r.x) as f64 / r.w as f64};
                let along=((full-peer_band.0)/(peer_band.1-peer_band.0)).clamp(0.,1.);
                let (x,y)=ScreenLayout::entry(self.layout.local,self.layout.direction,local_band,along,self.layout.inset);
                let mut actions=self.return_local(now_ms); actions.push(ControlAction::Warp{x,y}); return actions
            }
            return vec![ControlAction::Forward(InputEvent::Move{x:nx,y:ny,dx,dy})]
        }
        let enabled=match event {InputEvent::Key{..}=>self.share_keyboard,_=>self.share_mouse};
        if enabled {vec![ControlAction::Forward(event)]} else {vec![]}
    }
    pub fn return_local(&mut self,now_ms:u64)->Vec<ControlAction> {
        if self.state!=ControlState::Remote {return vec![]}
        self.state=ControlState::Local; self.last_switch_ms=Some(now_ms); self.buttons=0;
        self.local_cursor=None;self.peer_cursor=None;
        vec![ControlAction::ReleaseAll,ControlAction::Leave]
    }
    pub fn direction(&self)->Direction {self.layout.direction}
}
/// Only adjacent moves in the same connection generation may be combined.
#[derive(Default)]
pub struct MotionQueue {generation:u64,events:VecDeque<InputEvent>}
impl MotionQueue {
    pub fn reset(&mut self,generation:u64) {self.generation=generation;self.events.clear()}
    pub fn push(&mut self,generation:u64,event:InputEvent)->bool {
        if generation!=self.generation {return false}
        if let InputEvent::Move{x,y,dx,dy}=event {
            if let Some(InputEvent::Move{x:ox,y:oy,dx:odx,dy:ody})=self.events.back_mut() {
                *ox=x;*oy=y;*odx=odx.saturating_add(dx);*ody=ody.saturating_add(dy);return true
            }
        }
        self.events.push_back(event);true
    }
    pub fn pop(&mut self)->Option<InputEvent> {self.events.pop_front()}
    pub fn len(&self)->usize {self.events.len()}
    pub fn is_empty(&self)->bool {self.events.is_empty()}
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn motion_never_crosses_buttons_or_keys_and_discards_old_generation(){
 let mut q=MotionQueue::default();q.reset(1);
 let m=InputEvent::Move{x:1,y:1,dx:1,dy:1};
 q.push(1,m);q.push(1,m);q.push(1,InputEvent::Button{button:0,down:true});q.push(1,m);
 q.push(1,InputEvent::Key{vk:65,scan:0,extended:false,down:true});q.push(1,m);
 assert_eq!(q.len(),5);assert!(matches!(q.pop(),Some(InputEvent::Move{dx:2,..})));
 q.reset(2);assert!(!q.push(1,m));assert!(q.is_empty());
 }
}

#[cfg(test)] mod routing_tests {
 use super::*;
 use crate::geometry::{Rect,SharedBand};
 fn machine(d:Direction)->ControlMachine {
  ControlMachine::new(ScreenLayout{local:Rect::from([-100,-100,100,100]),peer:Rect::from([-200,-200,200,200]),direction:d,local_band:SharedBand(0.1,0.9),peer_band:SharedBand(0.2,0.8),inset:8})
 }
 #[test] fn four_directions_return_and_rearm(){
  for (d,x,y,dx,dy) in [(Direction::Right,-1,-50,-30,0),(Direction::Left,-100,-50,30,0),
      (Direction::Down,-50,-1,0,-30),(Direction::Up,-50,-100,0,30)] {
   let mut m=machine(d);
   assert!(matches!(m.process(InputEvent::Move{x,y,dx:-dx,dy:-dy},0).as_slice(),[ControlAction::Enter{..}]));
   let a=m.process(InputEvent::Move{x,y,dx,dy},1000);
   assert!(a.iter().any(|a|matches!(a,ControlAction::Warp{..})));
   assert_eq!(m.state,ControlState::Local);
   assert!(m.process(InputEvent::Move{x,y,dx:-dx,dy:-dy},1100).is_empty());
   assert!(matches!(m.process(InputEvent::Move{x,y,dx:-dx,dy:-dy},1700).as_slice(),[ControlAction::Enter{..}]));
  }
 }
 #[test] fn drag_and_outside_band_do_not_cross(){
  let mut m=machine(Direction::Right);
  m.process(InputEvent::Button{button:0,down:true},0);
  assert!(m.process(InputEvent::Move{x:-1,y:-50,dx:1,dy:0},0).is_empty());
  m.process(InputEvent::Button{button:0,down:false},0);
  // The cursor moved to a different point between independent scenarios.
  m.note_absolute_position(-2,-99);
  assert!(m.process(InputEvent::Move{x:-1,y:-99,dx:1,dy:0},0).is_empty());
 }
 #[test] fn outward_only_and_overshoot() {
  let mut m=machine(Direction::Right);
  assert!(m.process(InputEvent::Move{x:-1,y:-50,dx:-1,dy:0},0).is_empty());
  assert!(m.process(InputEvent::Move{x:-1,y:-50,dx:0,dy:1},0).is_empty());
  assert!(matches!(m.process(InputEvent::Move{x:2,y:-50,dx:3,dy:0},0).as_slice(),[ControlAction::Enter{..}]));
 }
}

#[cfg(test)]
mod paired_vertical_tests {
 use super::*;
 use crate::geometry::{Rect,SharedBand};
 fn machine(direction:Direction)->ControlMachine {
  ControlMachine::new(ScreenLayout{local:Rect::from([0,0,100,100]),peer:Rect::from([0,0,100,100]),
   direction,local_band:SharedBand::default(),peer_band:SharedBand::default(),inset:8})
 }
 #[test]
 fn upper_sender_moves_into_lower_receiver_and_returns_without_receiver_motion() {
  let mut upper=machine(Direction::Down);
  let mut lower=machine(Direction::Up);
  let enter=upper.process(InputEvent::Move{x:50,y:99,dx:0,dy:3},0);
  let [ControlAction::Enter{ratio}]=enter.as_slice() else {panic!("expected enter")};
  assert!(lower.peer_enter(0));
  let (x,y)=ScreenLayout::entry(lower.layout.local,lower.layout.direction,SharedBand::default(),*ratio,8);
  assert_eq!(y,8);
  lower.note_absolute_position(x,y);
  for t in 1..=4 {
   let actions=upper.process(InputEvent::Move{x:50,y:99,dx:0,dy:20},t*200);
   let [ControlAction::Forward(InputEvent::Move{x,y,..})]=actions.as_slice() else {panic!("expected move")};
   assert!(lower.layout.local.contains(*x,*y));
   lower.note_absolute_position(*x,*y);
  }
  let actions=upper.process(InputEvent::Move{x:50,y:0,dx:0,dy:-100},1000);
  assert!(actions.iter().any(|a|matches!(a,ControlAction::Leave)));
  let warp=actions.iter().find_map(|a|if let ControlAction::Warp{x,y}=a {Some((*x,*y))}else{None}).unwrap();
  assert_eq!(warp.1,91);
  lower.peer_leave(1000);
  // Receiver can subsequently use its own physical input.
  assert!(lower.process(InputEvent::Move{x:50,y:30,dx:0,dy:2},2000).is_empty());
  assert_eq!(upper.state,ControlState::Local);
 }
 #[test]
 fn blocked_crossing_clamps_virtual_cursor_and_rearms() {
  let mut m=machine(Direction::Up);
  m.set_physical_buttons(1);
  m.note_absolute_position(50,1);
  assert!(m.process(InputEvent::Move{x:50,y:0,dx:0,dy:-5},0).is_empty());
  m.set_physical_buttons(0);
  assert!(matches!(m.process(InputEvent::Move{x:50,y:0,dx:0,dy:-1},1).as_slice(),[ControlAction::Enter{..}]));
 }
}


#[cfg(test)]
mod virtual_regression_tests {
 use super::*;
 use crate::geometry::SharedBand;
 #[test]
 fn repeated_suppressed_moves_reach_shared_edge() {
  let mut m=ControlMachine::new(ScreenLayout{local:[0,0,100,100].into(),peer:[0,0,100,100].into(),
   direction:Direction::Up,local_band:SharedBand::default(),peer_band:SharedBand::default(),inset:8});
  m.note_absolute_position(50,10);
  // The system cursor stays at y=10 while the hook supplies y=6 on
  // successive suppressed moves. The virtual cursor must accumulate them.
  let mut entered=false;
  for t in 0..4 {
   let actions=m.process(InputEvent::Move{x:50,y:6,dx:0,dy:-4},t);
   entered |= actions.iter().any(|a|matches!(a,ControlAction::Enter{..}));
   if entered {break}
  }
  assert!(entered);
 }
}

#[cfg(test)]
mod cursor_reset_tests {
 use super::*;
 #[test]
 fn pause_and_disconnect_reanchor_on_next_physical_event() {
  let layout=ScreenLayout{local:[0,0,100,100].into(),peer:[0,0,100,100].into(),
   direction:Direction::Up,local_band:Default::default(),peer_band:Default::default(),inset:8};
  for pause in [false,true] {
   let mut m=ControlMachine::new(layout);
   m.note_absolute_position(50,90);
   if pause {m.pause();m.resume();} else {m.disconnect();}
   assert!(matches!(m.process(InputEvent::Move{x:50,y:0,dx:0,dy:-1},2000).as_slice(),[ControlAction::Enter{..}]));
  }
 }
}
