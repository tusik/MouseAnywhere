use super::{x, Desktop, Event, Message, XResult, BUTTONS, CURRENT_TIME, NONE};
use crate::{
    router::{Shared, NEXT, PREV},
    wire::Packet,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};
use x11rb::{
    connection::Connection,
    protocol::{xfixes::ConnectionExt as _, xproto::ConnectionExt as _},
};

pub fn capture(router: Shared, stop: Arc<AtomicBool>) -> Result<(), Message> {
    Desktop::open()
        .and_then(|d| d.run(router, stop))
        .map_err(|error| {
            eprintln!("MouseAnywhere: X11 capture failed: {error}");
            Message::X11Access
        })
}

fn button_packet(button: u8, down: bool) -> Option<Packet> {
    match button {
        4 if down => Some(Packet::Wheel(0, 120)),
        5 if down => Some(Packet::Wheel(0, -120)),
        6 if down => Some(Packet::Wheel(-120, 0)),
        7 if down => Some(Packet::Wheel(120, 0)),
        _ => BUTTONS
            .iter()
            .position(|&b| b == button)
            .map(|i| Packet::Button(i as u8, down)),
    }
}

impl Desktop {
    fn hotkeys(&self, enable: bool) -> XResult<()> {
        for code in [PREV, NEXT].into_iter().filter_map(|k| self.keys.code(k)) {
            if enable {
                // A shortcut owned by the window manager should not disable edge switching.
                let _ = self
                    .conn
                    .grab_key(
                        false,
                        self.root,
                        x::ModMask::ANY,
                        code,
                        x::GrabMode::ASYNC,
                        x::GrabMode::ASYNC,
                    )?
                    .check();
            } else {
                self.conn.ungrab_key(code, self.root, x::ModMask::ANY)?;
            }
        }
        self.conn.flush()?;
        Ok(())
    }

    // Dedicated connection: X automatically releases both grabs and restores
    // the cursor if the session ends or either operation fails.
    fn grab(&self, remote: bool, hide: bool) -> XResult<()> {
        const ASYNC: x::GrabMode = x::GrabMode::ASYNC;
        if remote {
            let keyboard = self
                .conn
                .grab_keyboard(false, self.root, CURRENT_TIME, ASYNC, ASYNC)?
                .reply()?;
            if keyboard.status != x::GrabStatus::SUCCESS {
                return Err("keyboard is busy".into());
            }
            let pointer = self
                .conn
                .grab_pointer(
                    false,
                    self.root,
                    x::EventMask::BUTTON_PRESS | x::EventMask::BUTTON_RELEASE,
                    ASYNC,
                    ASYNC,
                    NONE,
                    NONE,
                    CURRENT_TIME,
                )?
                .reply()?;
            if pointer.status != x::GrabStatus::SUCCESS {
                return Err("pointer is busy".into());
            }
            if hide {
                self.conn.xfixes_hide_cursor(self.root)?;
            }
        } else {
            if hide {
                self.conn.xfixes_show_cursor(self.root)?;
            }
            self.conn.ungrab_pointer(CURRENT_TIME)?;
            self.conn.ungrab_keyboard(CURRENT_TIME)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn run(&self, router: Shared, stop: Arc<AtomicBool>) -> XResult<()> {
        let hide = self
            .conn
            .xfixes_query_version(5, 0)
            .is_ok_and(|c| c.reply().is_ok_and(|v| v.major_version >= 4));
        let mut grabbed = false;
        let mut hotkeys = false;
        let mut previous = None;
        while !stop.load(Ordering::Acquire) {
            let (connected, shortcuts, edges) = {
                let r = router.lock().unwrap();
                (r.has_peers(), r.has_peers() && r.hotkeys, r.edge)
            };
            if shortcuts != hotkeys {
                self.hotkeys(shortcuts)?;
                hotkeys = shortcuts;
            }
            for _ in 0..128 {
                let Some(event) = self.conn.poll_for_event()? else {
                    break;
                };
                let packet = match event {
                    Event::KeyPress(e) | Event::KeyRelease(e) => {
                        let vk = self.keys.vk[e.detail as usize] as u16;
                        (vk != 0).then_some(Packet::Key(vk, matches!(event, Event::KeyPress(_))))
                    }
                    Event::ButtonPress(e) => button_packet(e.detail, true),
                    Event::ButtonRelease(e) => button_packet(e.detail, false),
                    _ => None,
                };
                if let Some(packet) = packet {
                    let mut r = router.lock().unwrap();
                    if (grabbed && r.remote())
                        || (shortcuts && matches!(packet, Packet::Key(PREV | NEXT, _)))
                    {
                        r.input(packet);
                    }
                }
            }
            let mut recenter = false;
            if connected && (grabbed || edges) {
                let p = self.conn.query_pointer(self.root)?.reply()?;
                let (x, y) = (i32::from(p.root_x), i32::from(p.root_y));
                let edge = x <= 0 || y <= 0 || x >= self.size.w - 1 || y >= self.size.h - 1;
                if let Some((px, py)) = previous.replace((x, y)) {
                    // While local, check for held keys only at a crossing. Do
                    // not move a drag or a partially typed shortcut off-screen.
                    if (px, py) != (x, y)
                        && (grabbed
                            || (edge
                                && u16::from(p.mask) & 0x1f00 == 0
                                && self
                                    .conn
                                    .query_keymap()?
                                    .reply()?
                                    .keys
                                    .iter()
                                    .all(|&b| b == 0)))
                    {
                        let mut r = router.lock().unwrap();
                        if r.remote() == grabbed {
                            r.motion(x, y, x - px, y - py);
                            recenter = grabbed
                                && (x < 32
                                    || y < 32
                                    || x >= self.size.w - 32
                                    || y >= self.size.h - 32);
                        }
                    }
                }
            } else {
                previous = None;
            }
            let (remote, warp) = {
                let mut r = router.lock().unwrap();
                if grabbed && !r.remote() {
                    // Local key-up events will no longer reach this connection.
                    r.release_hotkeys();
                }
                (r.remote(), r.warp.take())
            };
            if grabbed != remote {
                self.grab(remote, hide)?;
                grabbed = remote;
            }
            if let Some((x, y)) =
                warp.or_else(|| (recenter && remote).then_some((self.size.w / 2, self.size.h / 2)))
            {
                self.conn
                    .warp_pointer(NONE, self.root, 0, 0, 0, 0, x as i16, y as i16)?;
                self.conn.flush()?;
                previous = Some((x, y));
            }
            thread::sleep(Duration::from_millis(if grabbed {
                4
            } else if connected {
                8
            } else {
                50
            }));
        }
        Ok(())
    }
}

#[test]
fn wheel_has_one_packet_per_click() {
    assert_eq!(button_packet(4, true), Some(Packet::Wheel(0, 120)));
    assert_eq!(button_packet(4, false), None);
    assert_eq!(button_packet(6, true), Some(Packet::Wheel(-120, 0)));
    assert_eq!(button_packet(3, true), Some(Packet::Button(1, true)));
}
