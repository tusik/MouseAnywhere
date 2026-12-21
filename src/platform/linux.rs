mod host;
mod keys;
mod wayland;
use crate::{i18n::Message, wire::Screen};
use keys::Keys;
use std::{cell::OnceCell, collections::HashSet};
pub(crate) use wayland::Wayland;
use x11rb::{
    connection::Connection,
    protocol::{
        dpms::{self, ConnectionExt as _},
        xfixes::{self, ConnectionExt as _},
        xproto::{self as x, ConnectionExt as _},
        xtest::ConnectionExt as _,
        Event,
    },
    rust_connection::RustConnection as X11,
    CURRENT_TIME, NONE,
};

pub use host::capture;
type XResult<T> = Result<T, Box<dyn std::error::Error>>;

struct Desktop {
    conn: X11,
    root: x::Window,
    size: Screen,
    keys: Keys,
}
impl Desktop {
    fn open() -> XResult<Self> {
        let (conn, index) = X11::connect(None)?;
        let screen = &conn.setup().roots[index];
        let size = Screen {
            w: screen.width_in_pixels.into(),
            h: screen.height_in_pixels.into(),
        };
        if size.w > i16::MAX.into() || size.h > i16::MAX.into() {
            return Err("X11 root exceeds pointer coordinate range".into());
        }
        Ok(Self {
            root: screen.root,
            size,
            keys: Keys::load(&conn)?,
            conn,
        })
    }

    fn input(&self, kind: u8, detail: u8, x: i16, y: i16) -> XResult<()> {
        self.conn
            .xtest_fake_input(kind, detail, CURRENT_TIME, self.root, x, y, 0)?;
        self.conn.flush()?;
        Ok(())
    }
    fn wake(&self) -> XResult<()> {
        self.conn
            .force_screen_saver(x::ScreenSaver::RESET)?
            .check()?;
        // DPMS is optional (e.g. Xvfb). Never enable it or change timeouts.
        if let Ok(cookie) = self.conn.dpms_info() {
            if let Ok(info) = cookie.reply() {
                if info.state && info.power_level != dpms::DPMSMode::ON {
                    self.conn.dpms_force_level(dpms::DPMSMode::ON)?.check()?;
                }
            }
        }
        Ok(())
    }
}

// Each session owns a fresh worker thread. Keep its X connection on that
// worker, including while Injector::drop releases held keys.
thread_local! {
    static RECEIVER: OnceCell<Desktop> = const { OnceCell::new() };
}

pub fn is_wayland() -> bool {
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    session.eq_ignore_ascii_case("wayland")
        || (!session.eq_ignore_ascii_case("x11")
            && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|s| !s.is_empty()))
}

pub fn session_screen(host: bool) -> Result<Screen, Message> {
    let desktop = Desktop::open().map_err(|_| Message::X11Access)?;
    let size = desktop.size;
    if !host {
        desktop
            .conn
            .xtest_get_version(2, 2)
            .map_err(|_| Message::XTestUnavailable)?
            .reply()
            .map_err(|_| Message::XTestUnavailable)?;
        RECEIVER.with(|cell| cell.set(desktop).map_err(|_| Message::X11Access))?;
    }
    Ok(size)
}

#[derive(Default)]
pub(super) struct DisplayWake;
impl DisplayWake {
    pub(super) fn wake(&mut self) -> bool {
        RECEIVER.with(|cell| cell.get().is_some_and(|d| d.wake().is_ok()))
    }
}

fn inject(f: impl FnOnce(&Desktop) -> XResult<()>) {
    RECEIVER.with(|cell| {
        if let Some(d) = cell.get() {
            if let Err(error) = f(d) {
                eprintln!("MouseAnywhere: XTEST input failed: {error}");
            }
        }
    });
}

pub(super) fn move_to((x, y): (i32, i32), _: &HashSet<u8>) {
    inject(|d| d.input(x::MOTION_NOTIFY_EVENT, 0, x as i16, y as i16));
}
pub(super) fn key(k: u16, down: bool, _: &HashSet<u16>) {
    inject(|d| {
        if let Some(code) = d.keys.code(k) {
            d.input(
                if down {
                    x::KEY_PRESS_EVENT
                } else {
                    x::KEY_RELEASE_EVENT
                },
                code,
                0,
                0,
            )?;
        }
        Ok(())
    });
}
const BUTTONS: [u8; 3] = [1, 3, 2];
pub(super) fn button(b: u8, down: bool, _: (i32, i32)) {
    inject(|d| {
        d.input(
            if down {
                x::BUTTON_PRESS_EVENT
            } else {
                x::BUTTON_RELEASE_EVENT
            },
            BUTTONS[b as usize],
            0,
            0,
        )
    });
}
pub(super) fn wheel(x: i32, y: i32) {
    inject(|d| {
        for (delta, b) in [
            (y, if y > 0 { 4 } else { 5 }),
            (x, if x > 0 { 7 } else { 6 }),
        ] {
            for _ in 0..delta.unsigned_abs().div_ceil(120) {
                d.input(x::BUTTON_PRESS_EVENT, b, 0, 0)?;
                d.input(x::BUTTON_RELEASE_EVENT, b, 0, 0)?;
            }
        }
        Ok(())
    });
}

// Track only CLIPBOARD, never the desktop's primary selection (highlighted text).
pub struct ClipboardWatch {
    conn: X11,
    revision: u64,
}
impl ClipboardWatch {
    pub fn open() -> XResult<Self> {
        let (conn, index) = X11::connect(None)?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        let selection = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
        use xfixes::SelectionEventMask as Mask;
        conn.xfixes_select_selection_input(
            conn.setup().roots[index].root,
            selection,
            Mask::SET_SELECTION_OWNER
                | Mask::SELECTION_WINDOW_DESTROY
                | Mask::SELECTION_CLIENT_CLOSE,
        )?
        .check()?;
        Ok(Self { conn, revision: 0 })
    }
    pub fn revision(&mut self) -> u64 {
        // Round-trip before draining so that our own writes are accounted for.
        if self.conn.get_input_focus().is_ok_and(|c| c.reply().is_ok()) {
            while let Ok(Some(event)) = self.conn.poll_for_event() {
                if matches!(event, Event::XfixesSelectionNotify(_)) {
                    self.revision = self.revision.wrapping_add(1);
                }
            }
        }
        self.revision
    }
}

#[cfg(test)]
mod tests;
