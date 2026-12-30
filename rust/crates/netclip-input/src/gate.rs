use netclip_core::input::InputEvent;
use std::io;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Recapture,
    Toggle,
}
#[derive(Clone, Copy, Debug)]
struct Chord {
    mods: u8,
    main: Option<u16>,
}
fn modifier(v: u16) -> u8 {
    match v {
        0x10 | 0xa0 | 0xa1 => 1,
        0x11 | 0xa2 | 0xa3 => 2,
        0x12 | 0xa4 | 0xa5 => 4,
        0x5b | 0x5c => 8,
        _ => 0,
    }
}
fn parse(s: &str) -> io::Result<Chord> {
    let mut mods = 0;
    let mut main = None;
    let parts: Vec<_> = s
        .split('+')
        .map(|p| p.trim().to_ascii_lowercase())
        .collect();
    for (i, p) in parts.iter().enumerate() {
        let v = match p.as_str() {
            "ctrl" | "control" => 0x11,
            "alt" => 0x12,
            "shift" => 0x10,
            "win" | "lwin" | "rwin" => 0x5b,
            "home" => 0x24,
            "end" => 0x23,
            "pause" => 0x13,
            "insert" => 0x2d,
            "delete" | "del" => 0x2e,
            "esc" | "escape" => 0x1b,
            "space" => 0x20,
            "tab" => 9,
            _ if p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric() => {
                p.as_bytes()[0].to_ascii_uppercase() as u16
            }
            _ if p.starts_with('f') => p[1..]
                .parse::<u16>()
                .ok()
                .filter(|n| (1..=24).contains(n))
                .map(|n| 0x70 + n - 1)
                .unwrap_or(0),
            _ => 0,
        };
        if v == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid hotkey {s}"),
            ));
        }
        if modifier(v) != 0 {
            mods |= modifier(v)
        } else if i == parts.len() - 1 && main.is_none() {
            main = Some(v)
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid hotkey {s}"),
            ));
        }
    }
    Ok(Chord { mods, main })
}
#[derive(Clone)]
pub struct Hotkeys {
    bindings: Vec<(Chord, Action)>,
    local: Vec<Chord>,
    pub forward_media: bool,
}
impl Hotkeys {
    pub fn new(
        recapture: &str,
        toggle: &str,
        local: &[String],
        forward_media: bool,
    ) -> io::Result<Self> {
        let mut bindings = vec![];
        for (s, a) in [(recapture, Action::Recapture), (toggle, Action::Toggle)] {
            if !s.trim().is_empty() {
                let c = parse(s)?;
                if c.main.is_none() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "escape hotkey needs a main key",
                    ));
                }
                bindings.push((c, a))
            }
        }
        Ok(Self {
            bindings,
            local: local
                .iter()
                .filter(|s| !s.trim().is_empty())
                .map(|s| parse(s))
                .collect::<io::Result<_>>()?,
            forward_media,
        })
    }
}
pub(crate) struct Decision {
    pub swallow: bool,
    pub forward: bool,
    pub action: Option<Action>,
    pub releases: Vec<InputEvent>,
}
pub(crate) struct Gate {
    hot: Hotkeys,
    held: [bool; 256],
    forwarded: [Option<(u16, bool)>; 256],
    protected: u8,
    consumed: [bool; 256],
}
impl Gate {
    pub fn new(hot: Hotkeys) -> Self {
        let mut held=[false;256];
        for (vk,slot) in held.iter_mut().enumerate() {
            *slot=unsafe {windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk as i32)}<0;
        }
        Self {
            hot,
            held,
            forwarded: [None; 256],
            protected: 0,
            consumed: [false; 256],
        }
    }
    pub fn reset_forwarded(&mut self) {
        self.forwarded = [None; 256];
        self.protected = 0
    }
    pub fn key(&mut self, event: InputEvent, remote: bool) -> Decision {
        let InputEvent::Key {
            vk,
            scan,
            extended,
            down,
        } = event
        else {
            unreachable!()
        };
        let i = vk as usize;
        let mut d = Decision {
            swallow: remote,
            forward: false,
            action: None,
            releases: vec![],
        };
        if i >= 256 {
            return d;
        }
        let repeat = down && self.held[i];
        self.held[i] = down;
        let mods = self
            .held
            .iter()
            .enumerate()
            .filter(|(_, v)| **v)
            .fold(0, |a, (k, _)| a | modifier(k as u16));
        if down && !repeat {
            if let Some((_, a)) = self
                .hot
                .bindings
                .iter()
                .find(|(c, _)| c.main == Some(vk) && c.mods == mods)
            {
                d.action = Some(*a);
                self.consumed[i] = true;
                d.swallow = false;
                return d;
            }
        }
        if self.consumed[i] {
            if !down {
                self.consumed[i] = false
            }
            d.swallow = false;
            return d;
        }
        if !remote {
            return d;
        }
        if self.protected & mods != self.protected {
            self.protected = 0;
        }
        let matched = self.hot.local.iter().any(|c| c.mods != 0 && c.mods == mods);
        if matched && self.protected == 0 {
            self.protected = mods;
            for (k, slot) in self.forwarded.iter_mut().enumerate() {
                if let Some((s, e)) = slot.take() {
                    d.releases.push(InputEvent::Key {
                        vk: k as u16,
                        scan: s,
                        extended: e,
                        down: false,
                    });
                }
            }
        }
        if self.protected != 0 {
            return d;
        }
        let media = matches!(vk, 0xad..=0xb7);
        if media && !self.hot.forward_media {
            return d;
        }
        if down {
            self.forwarded[i] = Some((scan, extended));
            d.forward = true
        } else if self.forwarded[i].take().is_some() {
            d.forward = true
        }
        d
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn k(v: u16, d: bool) -> InputEvent {
        InputEvent::Key {
            vk: v,
            scan: v,
            extended: false,
            down: d,
        }
    }
    fn gate() -> Gate {
        Gate::new(
            Hotkeys::new(
                "ctrl+alt+home",
                "ctrl+alt+pause",
                &["ctrl+shift+esc".into()],
                false,
            )
            .unwrap(),
        )
    }
    #[test]
    fn escape_and_repeat() {
        let mut g = gate();
        g.key(k(0xa2, true), true);
        g.key(k(0xa4, true), true);
        let d = g.key(k(0x24, true), true);
        assert_eq!(d.action, Some(Action::Recapture));
        assert!(!d.swallow);
        assert_eq!(g.key(k(0x24, true), true).action, None);
    }
    #[test]
    fn local_chord_releases_forwarded_modifiers() {
        let mut g = gate();
        assert!(g.key(k(0xa2, true), true).forward);
        let shift = g.key(k(0xa0, true), true);
        assert!(!shift.forward);
        assert_eq!(shift.releases.len(), 1);
        let d = g.key(k(0x1b, true), true);
        assert!(!d.forward);
        assert_eq!(d.releases.len(), 0);
        assert!(!g.key(k(0xa2, false), true).forward);
        g.key(k(0xa0, false), true);
        assert!(g.key(k(65, true), true).forward);
    }
    #[test]
    fn bad_specs() {
        assert!(Hotkeys::new("ctrl+bogus", "", &[], false).is_err());
    }
}
