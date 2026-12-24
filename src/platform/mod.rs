use crate::{desktop::Desktop, wire::Packet};
use std::collections::HashSet;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;

#[cfg(not(target_os = "linux"))]
pub fn session_desktop(host: bool) -> Result<Desktop, crate::i18n::Message> {
    if !host {
        check_receiver_access()?;
    }
    Ok(desktop())
}

#[derive(Default)]
pub struct Injector {
    #[cfg(target_os = "linux")]
    pub(crate) wayland: Option<Box<Wayland>>,
    focused: bool,
    display: DisplayWake,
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
    // Only a transition into this receiver should reset its display idle timer.
    fn set_focus(&mut self, active: bool) -> bool {
        let entering = active && !self.focused;
        self.release();
        self.focused = active;
        entering
    }
    pub fn apply(&mut self, p: Packet, desktop: &Desktop) {
        if let Packet::Focus(active) = p {
            let entering = self.set_focus(active);
            #[cfg(target_os = "linux")]
            if let Some(w) = &mut self.wayland {
                w.send(Packet::Focus(active));
                return;
            }
            if entering && !self.display.wake() {
                eprintln!("MouseAnywhere: display wake request failed");
            }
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
                self.emit(Packet::Key(k, down));
            }
            Packet::Button(b, down) if b < 3 => {
                if down {
                    self.buttons.insert(b);
                } else if !self.buttons.remove(&b) {
                    return;
                }
                self.emit(Packet::Button(b, down));
            }
            Packet::Wheel(x, y) => self.emit(Packet::Wheel(
                x.clamp(-12000, 12000),
                y.clamp(-12000, 12000),
            )),
            Packet::Move(x, y) => {
                self.pos = desktop.native(desktop.motion(desktop.relative(self.pos), (x, y)));
                self.emit(Packet::Move(self.pos.0, self.pos.1));
            }
            _ => (),
        }
    }
    fn emit(&mut self, p: Packet) {
        #[cfg(target_os = "linux")]
        if let Some(w) = &mut self.wayland {
            w.send(p);
            return;
        }
        match p {
            Packet::Key(k, down) => key(k, down, &self.held),
            Packet::Button(b, down) => button(b, down, self.pos),
            Packet::Wheel(x, y) => wheel(x, y),
            Packet::Move(x, y) => move_to((x, y), &self.buttons),
            _ => unreachable!(),
        }
    }
    pub fn release(&mut self) {
        self.focused = false;
        for k in std::mem::take(&mut self.held) {
            self.emit(Packet::Key(k, false));
        }
        for b in std::mem::take(&mut self.buttons) {
            self.emit(Packet::Button(b, false));
        }
    }
}
impl Drop for Injector {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_only_on_entry_and_reentry() {
        let mut injector = Injector::default();
        assert!(!injector.set_focus(false));
        assert!(injector.set_focus(true));
        assert!(!injector.set_focus(true));
        assert!(!injector.set_focus(false));
        assert!(injector.set_focus(true));
        injector.release();
        assert!(injector.set_focus(true));
    }

    #[test]
    #[ignore = "requests display wake on the current desktop"]
    fn system_accepts_display_wake() {
        #[cfg(target_os = "linux")]
        session_screen(false).unwrap();
        let mut injector = Injector::default();
        assert!(injector.display.wake());
        assert!(injector.display.wake());
    }
}
