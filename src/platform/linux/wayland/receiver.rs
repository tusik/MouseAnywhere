use super::{codes, Result};
use crate::wire::{Packet, Screen};
use reis::{
    ei,
    event::{Connection, Device, DeviceCapability as Cap, EiEvent},
};
use rustix::time::{clock_gettime, ClockId};

#[derive(Default)]
pub(super) struct Receiver {
    devices: Vec<Device>,
    active: bool,
    sequence: u32,
    origin: (u32, u32),
}

impl Receiver {
    pub fn event(&mut self, event: EiEvent) -> Result<()> {
        match event {
            EiEvent::DeviceResumed(e) => self.devices.push(e.device),
            EiEvent::DeviceRemoved(_) | EiEvent::DevicePaused(_)
                if event.device().is_some_and(|d| self.devices.contains(d)) =>
            {
                return Err("Wayland input device changed".into())
            }
            _ => (),
        }
        Ok(())
    }

    fn device(&self, cap: Cap) -> Option<&Device> {
        self.devices.iter().find(|d| d.has_capability(cap))
    }

    pub fn screen(&mut self) -> Option<Screen> {
        self.device(Cap::Keyboard)?;
        self.device(Cap::Button)?;
        self.device(Cap::Scroll)?;
        let pointer = self.device(Cap::PointerAbsolute)?;
        let mut regions = pointer.regions().iter();
        let r = regions.next()?;
        let (mut x, mut y, mut right, mut bottom) = (
            r.x,
            r.y,
            r.x.checked_add(r.width)?,
            r.y.checked_add(r.height)?,
        );
        for r in regions {
            x = x.min(r.x);
            y = y.min(r.y);
            right = right.max(r.x.checked_add(r.width)?);
            bottom = bottom.max(r.y.checked_add(r.height)?);
        }
        self.origin = (x, y);
        Some(Screen {
            w: (right - x).try_into().ok()?,
            h: (bottom - y).try_into().ok()?,
        })
    }

    pub fn send(&mut self, conn: &Connection, packet: Packet) {
        if let Packet::Focus(active) = packet {
            if self.active == active {
                return;
            }
            self.active = active;
            self.sequence = self.sequence.wrapping_add(1);
            for d in &self.devices {
                if active {
                    d.device().start_emulating(conn.serial(), self.sequence);
                } else {
                    d.device().stop_emulating(conn.serial());
                }
            }
            return;
        }
        if !self.active {
            return;
        }
        let Some(d) = (match packet {
            Packet::Move(x, y) => self.device(Cap::PointerAbsolute).inspect(|d| {
                d.interface::<ei::PointerAbsolute>()
                    .unwrap()
                    .motion_absolute(
                        (self.origin.0 + x as u32) as f32,
                        (self.origin.1 + y as u32) as f32,
                    );
            }),
            Packet::Key(key, down) => codes::evdev(key).and_then(|code| {
                self.device(Cap::Keyboard).inspect(|d| {
                    use ei::keyboard::KeyState;
                    d.interface::<ei::Keyboard>().unwrap().key(
                        code,
                        if down {
                            KeyState::Press
                        } else {
                            KeyState::Released
                        },
                    );
                })
            }),
            Packet::Button(n, down) => self.device(Cap::Button).inspect(|d| {
                use ei::button::ButtonState;
                d.interface::<ei::Button>().unwrap().button(
                    codes::BTN_LEFT + u32::from(n),
                    if down {
                        ButtonState::Press
                    } else {
                        ButtonState::Released
                    },
                );
            }),
            Packet::Wheel(x, y) => self.device(Cap::Scroll).inspect(|d| {
                d.interface::<ei::Scroll>().unwrap().scroll_discrete(x, -y);
            }),
            _ => None,
        }) else {
            return;
        };

        let now = clock_gettime(ClockId::Monotonic);
        let us = now.tv_sec as u64 * 1_000_000 + now.tv_nsec as u64 / 1_000;
        d.device().frame(conn.serial(), us);
    }
}
