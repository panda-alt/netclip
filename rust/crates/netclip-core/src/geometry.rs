use serde::{Serialize,Deserialize};
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize,Default)]
#[serde(rename_all="lowercase")]
pub enum Direction { Left, #[default] Right, Up, Down }
impl Direction {
    pub fn opposite(self)->Self {match self {Self::Left=>Self::Right,Self::Right=>Self::Left,Self::Up=>Self::Down,Self::Down=>Self::Up}}
    pub fn horizontal(self)->bool {matches!(self,Self::Left|Self::Right)}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(from="[i32;4]",into="[i32;4]")]
pub struct Rect {pub x:i32,pub y:i32,pub w:i32,pub h:i32}
impl From<[i32;4]> for Rect {fn from(v:[i32;4])->Self {Self{x:v[0],y:v[1],w:v[2],h:v[3]}}}
impl From<Rect> for [i32;4] {fn from(r:Rect)->Self {[r.x,r.y,r.w,r.h]}}
impl Rect {
    pub fn valid(self)->bool {self.w>0 && self.h>0 && self.x.checked_add(self.w).is_some() && self.y.checked_add(self.h).is_some()}
    pub fn contains(self,x:i32,y:i32)->bool {self.valid() && x>=self.x && y>=self.y && x<self.x+self.w && y<self.y+self.h}
    pub fn clamp(self,x:i32,y:i32)->(i32,i32) {(x.clamp(self.x,self.x+self.w-1),y.clamp(self.y,self.y+self.h-1))}
}
#[derive(Debug,Clone,Copy,PartialEq,Serialize,Deserialize)]
#[serde(from="[f64;2]",into="[f64;2]")]
pub struct SharedBand(pub f64,pub f64);
impl Default for SharedBand {fn default()->Self {Self(0.,1.)}}
impl From<[f64;2]> for SharedBand {fn from(v:[f64;2])->Self {Self(v[0],v[1])}}
impl From<SharedBand> for [f64;2] {fn from(v:SharedBand)->Self {[v.0,v.1]}}
impl SharedBand {pub fn valid(self)->bool {self.0>=0. && self.1<=1. && self.1-self.0>=0.2-1e-9}}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize,Default)]
#[serde(rename_all="lowercase")]
pub enum Alignment {Start, #[default] Center, End}
#[derive(Debug,Clone,Copy)]
pub struct ScreenLayout {pub local:Rect,pub peer:Rect,pub direction:Direction,pub local_band:SharedBand,pub peer_band:SharedBand,pub inset:u32}
impl ScreenLayout {
    pub fn shared_spans(&self,alignment:Alignment)->Option<(SharedBand,SharedBand)> {
        if !self.valid(){return None}
        let p=self.peer_global_rect(alignment);
        let (l0,ln,p0,pn)=if self.direction.horizontal() {
            (self.local.y,self.local.h,p.y,p.h)
        } else {(self.local.x,self.local.w,p.x,p.w)};
        let lo=(l0 as f64+self.local_band.0*ln as f64).max(p0 as f64+self.peer_band.0*pn as f64);
        let hi=(l0 as f64+self.local_band.1*ln as f64).min(p0 as f64+self.peer_band.1*pn as f64);
        if hi<=lo {return None}
        Some((SharedBand((lo-l0 as f64)/ln as f64,(hi-l0 as f64)/ln as f64),
              SharedBand((lo-p0 as f64)/pn as f64,(hi-p0 as f64)/pn as f64)))
    }
    pub fn peer_global_rect(&self,alignment:Alignment)->Rect {
        let l=self.local;let p=self.peer;
        let offset=|a:i32,b:i32|match alignment {Alignment::Start=>0,Alignment::Center=>(a-b).div_euclid(2),Alignment::End=>a-b};
        let (x,y)=match self.direction {
            Direction::Right=>(l.x.saturating_add(l.w),l.y.saturating_add(offset(l.h,p.h))),
            Direction::Left=>(l.x.saturating_sub(p.w),l.y.saturating_add(offset(l.h,p.h))),
            Direction::Down=>(l.x.saturating_add(offset(l.w,p.w)),l.y.saturating_add(l.h)),
            Direction::Up=>(l.x.saturating_add(offset(l.w,p.w)),l.y.saturating_sub(p.h))
        };
        Rect{x,y,w:p.w,h:p.h}
    }
    pub fn valid(&self)->bool {self.local.valid()&&self.peer.valid()&&self.local_band.valid()&&self.peer_band.valid()}
    pub fn crossing_ratio(&self,x:i32,y:i32,edge:u32)->Option<f64> {
        self.crossing_ratio_aligned(x,y,edge,Alignment::Center)
    }
    pub fn crossing_ratio_aligned(&self,x:i32,y:i32,edge:u32,alignment:Alignment)->Option<f64> {
        if !self.valid() || !self.local.contains(x,y) {return None}
        let (local_band,_)=self.shared_spans(alignment)?;
        let r=self.local; let d=edge.min(i32::MAX as u32) as i32;
        let hit=match self.direction {Direction::Left=>x-r.x<d,Direction::Right=>r.x+r.w-1-x<d,Direction::Up=>y-r.y<d,Direction::Down=>r.y+r.h-1-y<d};
        if !hit {return None}
        let (v,n)=if self.direction.horizontal(){(y-r.y,r.h)}else{(x-r.x,r.w)};
        let t=v as f64/n as f64;
        if t<local_band.0 || t>=local_band.1 {return None}
        Some(((t-local_band.0)/(local_band.1-local_band.0)).clamp(0.,1.))
    }
    pub fn entry(rect:Rect,side:Direction,band:SharedBand,ratio:f64,inset:u32)->(i32,i32) {
        let k=(inset as i64).min((rect.w as i64/2-1).max(0)).min((rect.h as i64/2-1).max(0)) as i32;
        let (base,n)=if side.horizontal(){(rect.y,rect.h)}else{(rect.x,rect.w)};
        let lo=base+(band.0*n as f64) as i32;
        let hi=base+(band.1*n as f64) as i32-1;
        let along=(lo as f64+(hi.max(lo)-lo) as f64*ratio.clamp(0.,1.)).round() as i32;
        match side {Direction::Left=>(rect.x+k,along),Direction::Right=>(rect.x+rect.w-1-k,along),Direction::Up=>(along,rect.y+k),Direction::Down=>(along,rect.y+rect.h-1-k)}
    }
}
#[cfg(test)] mod tests {use super::*; #[test] fn negative_coordinates_and_bands(){let s=ScreenLayout{local:[-100,0,100,100].into(),peer:[0,0,200,100].into(),direction:Direction::Right,local_band:SharedBand(0.1,0.9),peer_band:SharedBand::default(),inset:8};assert!(s.crossing_ratio(-1,5,2).is_none());assert!(s.crossing_ratio(-1,50,2).is_some());assert_eq!(ScreenLayout::entry(s.peer,Direction::Left,s.peer_band,0.5,8),(8,50));}}

#[cfg(test)] mod alignment_tests {
 use super::*;
 #[test] fn alignment_offsets_different_sizes() {
  let s=ScreenLayout{local:[-100,20,100,100].into(),peer:[0,0,80,60].into(),direction:Direction::Right,
   local_band:SharedBand::default(),peer_band:SharedBand::default(),inset:8};
  assert_eq!(s.peer_global_rect(Alignment::Start).y,20);
  assert_eq!(s.peer_global_rect(Alignment::Center).y,40);
  assert_eq!(s.peer_global_rect(Alignment::End).y,60);
 }
}

#[cfg(test)] mod shared_intersection_tests {
 use super::*;
 #[test] fn physical_overlap_limits_configured_bands() {
  let s=ScreenLayout{local:[0,0,100,100].into(),peer:[0,0,80,60].into(),direction:Direction::Right,
   local_band:SharedBand(0.1,0.9),peer_band:SharedBand(0.1,0.9),inset:8};
  let (local,peer)=s.shared_spans(Alignment::Center).unwrap();
  assert!((local.0-0.26).abs()<1e-9 && (local.1-0.74).abs()<1e-9);
  assert!((peer.0-0.1).abs()<1e-9 && (peer.1-0.9).abs()<1e-9);
  assert!(s.crossing_ratio_aligned(99,20,2,Alignment::Center).is_none());
  assert!(s.crossing_ratio_aligned(99,50,2,Alignment::Center).is_some());
  let (start,_)=s.shared_spans(Alignment::Start).unwrap();
  assert!((start.0-0.1).abs()<1e-9 && (start.1-0.54).abs()<1e-9);
 }
 #[test] fn vertical_overlap_uses_width() {
  let s=ScreenLayout{local:[-100,0,100,100].into(),peer:[0,0,60,80].into(),direction:Direction::Down,
   local_band:SharedBand::default(),peer_band:SharedBand::default(),inset:8};
  let (local,peer)=s.shared_spans(Alignment::End).unwrap();
  assert!((local.0-0.4).abs()<1e-9 && (local.1-1.).abs()<1e-9);
  assert_eq!(peer,SharedBand::default());
  assert!(s.crossing_ratio_aligned(-80,99,2,Alignment::End).is_none());
 }
}
