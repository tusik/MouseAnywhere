// EI uses Linux evdev codes. Keep the same physical shortcut keys as the
// Windows and macOS backends and let the receiving layout apply modifiers.
const KEYS: &[(u32, u16)] = &[
    (1, 0x1b),
    (12, 0xbd),
    (13, 0xbb),
    (14, 8),
    (15, 9),
    (26, 0xdb),
    (27, 0xdd),
    (28, 13),
    (29, 0xa2),
    (39, 0xba),
    (40, 0xde),
    (41, 0xc0),
    (42, 0xa0),
    (43, 0xdc),
    (51, 0xbc),
    (52, 0xbe),
    (53, 0xbf),
    (54, 0xa1),
    (55, 0x6a),
    (56, 0xa4),
    (57, 32),
    (58, 0x14),
    (69, 0x90),
    (70, 0x91),
    (71, 0x67),
    (72, 0x68),
    (73, 0x69),
    (74, 0x6d),
    (75, 0x64),
    (76, 0x65),
    (77, 0x66),
    (78, 0x6b),
    (79, 0x61),
    (80, 0x62),
    (81, 0x63),
    (82, 0x60),
    (83, 0x6e),
    (86, 0xe2),
    (87, 0x7a),
    (88, 0x7b),
    (96, 13),
    (97, 0xa3),
    (98, 0x6f),
    (99, 0x2c),
    (100, 0xa5),
    (102, 0x24),
    (103, 0x26),
    (104, 0x21),
    (105, 0x25),
    (106, 0x27),
    (107, 0x23),
    (108, 0x28),
    (109, 0x22),
    (110, 0x2d),
    (111, 0x2e),
    (119, 0x13),
    (125, 0x5b),
    (126, 0x5c),
    (127, 0x5d),
];
const ROWS: &[(u32, &[u8])] = &[
    (2, b"1234567890"),
    (16, b"QWERTYUIOP"),
    (30, b"ASDFGHJKL"),
    (44, b"ZXCVBNM"),
];

pub fn vk(key: u32) -> Option<u16> {
    match key {
        59..=68 => Some((key - 59) as u16 + 0x70),
        183..=194 => Some((key - 183) as u16 + 0x7c),
        _ => ROWS
            .iter()
            .find_map(|(start, row)| {
                row.get(key.checked_sub(*start)? as usize)
                    .copied()
                    .map(u16::from)
            })
            .or_else(|| {
                KEYS.iter()
                    .find_map(|&(code, vk)| (code == key).then_some(vk))
            }),
    }
}

pub fn evdev(key: u16) -> Option<u32> {
    match key {
        0x10 => Some(42),
        0x11 => Some(29),
        0x12 => Some(56),
        0x70..=0x79 => Some(u32::from(key - 0x70) + 59),
        0x7c..=0x87 => Some(u32::from(key - 0x7c) + 183),
        _ => ROWS
            .iter()
            .find_map(|(start, row)| {
                row.iter()
                    .position(|&v| u16::from(v) == key)
                    .map(|i| start + i as u32)
            })
            .or_else(|| {
                KEYS.iter()
                    .find_map(|&(code, vk)| (vk == key).then_some(code))
            }),
    }
}

pub const BTN_LEFT: u32 = 0x110;

#[test]
fn evdev_round_trip() {
    for code in 1..=194 {
        if let Some(key) = vk(code) {
            assert_eq!(evdev(key), Some(if code == 96 { 28 } else { code }));
        }
    }
    assert_eq!(vk(68), Some(crate::router::HOME));
    assert_eq!(evdev(0x11), Some(29));
    assert_eq!(vk(47), Some(0x56));
    assert_eq!(vk(u32::MAX), None);
}
