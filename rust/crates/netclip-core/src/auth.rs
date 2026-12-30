use hmac::{Hmac,Mac};
use sha2::Sha256;
use rand::{RngCore,rngs::OsRng};
use crate::protocol::{Channel,VERSION,hex};
type HmacSha256=Hmac<Sha256>;
pub fn nonce()->[u8;16] {let mut b=[0;16];OsRng.fill_bytes(&mut b);b}
fn mac(psk:&str,nonce:&[u8;16],name:&str,channel:Channel)->HmacSha256 {
    let mut m=HmacSha256::new_from_slice(psk.as_bytes()).expect("HMAC accepts any key size");
    m.update(b"netclip-v2\0");m.update(&VERSION.to_be_bytes());m.update(nonce);
    m.update(&[match channel {Channel::Input=>0,Channel::Clipboard=>1,Channel::File=>2}]);
    m.update(name.as_bytes());m
}
pub fn tag(psk:&str,nonce:&[u8;16],name:&str,channel:Channel)->String {hex(&mac(psk,nonce,name,channel).finalize().into_bytes())}
pub fn verify(psk:&str,nonce:&[u8;16],name:&str,channel:Channel,tag:&str)->bool {
    if tag.len()!=64 || !tag.is_ascii(){return false}
    let bytes:Result<Vec<u8>,_>=(0..64).step_by(2).map(|i|u8::from_str_radix(&tag[i..i+2],16)).collect();
    bytes.is_ok_and(|b|mac(psk,nonce,name,channel).verify_slice(&b).is_ok())
}
pub fn decode_nonce(s:&str)->Option<[u8;16]> {
    if s.len()!=32 || !s.is_ascii(){return None}
    let mut out=[0;16];for i in 0..16 {out[i]=u8::from_str_radix(&s[i*2..i*2+2],16).ok()?;}Some(out)
}
#[cfg(test)] mod tests {use super::*;#[test] fn binds_channel_and_name(){let n=nonce();let t=tag("test",&n,"a",Channel::Input);assert!(verify("test",&n,"a",Channel::Input,&t));assert!(!verify("test",&n,"a",Channel::File,&t));assert!(!verify("test",&n,"b",Channel::Input,&t));}}
