use crate::wire::{Packet, Screen};
use std::collections::HashSet;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;

#[derive(Default)]
pub struct Injector {
    focused: bool,
    held: HashSet<u16>,
    buttons: HashSet<u8>,
    pos: (i32, i32),
}

impl Injector {
    pub fn is_paste(&self, p: &Packet) -> bool {
        let modifiers = if cfg!(target_os = "macos") {
            &[0x5b, 0x5c][..]
        } else {
            &[0x11, 0xa2, 0xa3][..]
        };
        matches!(p, Packet::Key(0x56, true)) && modifiers.iter().any(|k| self.held.contains(k))
    }
    pub fn apply(&mut self, p: Packet, size: Screen) {
        if let Packet::Focus(active) = p {
            self.release();
            self.focused = active;
            return;
        }
        if !self.focused {
            return;
        }
        match p {
            Packet::Key(k, down) if (8..=254).contains(&k) => {
                if down {
                    self.held.insert(k);
                } else if !self.held.remove(&k) {
                    return;
                }
                key(k, down, &self.held);
            }
            Packet::Button(b, down) if b < 3 => {
                if down {
                    self.buttons.insert(b);
                } else if !self.buttons.remove(&b) {
                    return;
                }
                button(b, down, self.pos);
            }
            Packet::Wheel(x, y) => wheel(x.clamp(-12000, 12000), y.clamp(-12000, 12000)),
            Packet::Move(x, y) => {
                self.pos = (x.clamp(0, size.w - 1), y.clamp(0, size.h - 1));
                move_to(self.pos, &self.buttons);
            }
            _ => (),
        }
    }
    pub fn release(&mut self) {
        self.focused = false;
        for k in std::mem::take(&mut self.held) {
            key(k, false, &self.held);
        }
        for b in self.buttons.drain() {
            button(b, false, self.pos);
        }
    }
}
impl Drop for Injector {
    fn drop(&mut self) {
        self.release();
    }
}
