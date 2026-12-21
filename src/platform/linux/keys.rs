use super::{XResult, X11};
use x11rb::{connection::Connection, protocol::xproto::ConnectionExt};
use xkeysym::key as k;

// The wire format uses Windows virtual keys. Resolve the server's actual X
// keycodes instead of assuming the common evdev offset.
fn virtual_key(sym: u32) -> Option<u8> {
    Some(match sym {
        k::a..=k::z => (sym - k::a) as u8 + b'A',
        k::A..=k::Z | k::_0..=k::_9 => sym as u8,
        k::F1..=k::F24 => (sym - k::F1) as u8 + 0x70,
        k::KP_0..=k::KP_9 => (sym - k::KP_0) as u8 + 0x60,
        k::BackSpace => 8,
        k::Tab => 9,
        k::Return | k::KP_Enter => 13,
        k::Pause => 0x13,
        k::Caps_Lock => 0x14,
        k::Escape => 0x1b,
        k::space => 0x20,
        k::Page_Up => 0x21,
        k::Page_Down => 0x22,
        k::End => 0x23,
        k::Home => 0x24,
        k::Left => 0x25,
        k::Up => 0x26,
        k::Right => 0x27,
        k::Down => 0x28,
        k::Print => 0x2c,
        k::Insert => 0x2d,
        k::Delete => 0x2e,
        k::Super_L => 0x5b,
        k::Super_R => 0x5c,
        k::Menu => 0x5d,
        k::KP_Multiply => 0x6a,
        k::KP_Add => 0x6b,
        k::KP_Subtract => 0x6d,
        k::KP_Decimal => 0x6e,
        k::KP_Divide => 0x6f,
        k::Num_Lock => 0x90,
        k::Scroll_Lock => 0x91,
        k::Shift_L => 0xa0,
        k::Shift_R => 0xa1,
        k::Control_L => 0xa2,
        k::Control_R => 0xa3,
        k::Alt_L => 0xa4,
        k::Alt_R | k::ISO_Level3_Shift => 0xa5,
        k::semicolon => 0xba,
        k::equal => 0xbb,
        k::comma => 0xbc,
        k::minus => 0xbd,
        k::period => 0xbe,
        k::slash => 0xbf,
        k::grave => 0xc0,
        k::bracketleft => 0xdb,
        k::backslash => 0xdc,
        k::bracketright => 0xdd,
        k::apostrophe => 0xde,
        _ => return None,
    })
}

pub(super) struct Keys {
    pub vk: [u8; 256],
    code: [u8; 256],
}
impl Keys {
    pub fn load(conn: &X11) -> XResult<Self> {
        let setup = conn.setup();
        let min = setup.min_keycode;
        let reply = conn
            .get_keyboard_mapping(min, setup.max_keycode - min + 1)?
            .reply()?;
        let mut keys = Self {
            vk: [0; 256],
            code: [0; 256],
        };
        for (code, symbols) in
            (min..=setup.max_keycode).zip(reply.keysyms.chunks(reply.keysyms_per_keycode as usize))
        {
            // NumLock digits normally occupy the second level of keypad keys.
            if let Some(vk) = symbols.iter().copied().find_map(virtual_key) {
                keys.vk[code as usize] = vk;
                if keys.code[vk as usize] == 0 {
                    keys.code[vk as usize] = code;
                }
            }
        }
        for (generic, left) in [(0x10, 0xa0), (0x11, 0xa2), (0x12, 0xa4)] {
            keys.code[generic] = keys.code[left];
        }
        Ok(keys)
    }

    pub fn code(&self, key: u16) -> Option<u8> {
        self.code
            .get(key as usize)
            .copied()
            .filter(|code| *code != 0)
    }
}

#[test]
fn common_keys_match_protocol() {
    for (sym, vk) in [
        (k::a, 65),
        (k::z, 90),
        (k::F10, 0x79),
        (k::Control_L, 0xa2),
        (k::Super_R, 0x5c),
        (k::KP_8, 0x68),
    ] {
        assert_eq!(virtual_key(sym), Some(vk));
    }
    assert_eq!(virtual_key(0), None);
}
