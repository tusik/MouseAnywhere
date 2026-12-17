use crate::wire::{Id, Link, Packet, Screen, LOCAL_PLATFORM};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub type Shared = Arc<Mutex<Router>>;
pub const LOCAL: Id = 0;
pub const PREV: u16 = 0x77; // F8
pub const NEXT: u16 = 0x78;
pub const HOME: u16 = 0x79;

// Translate the modifier itself, including key-up, so shifted shortcuts,
// repeated keys and keyboard layouts remain the target OS's responsibility.
fn swap_modifier(code: u16) -> u16 {
    match code {
        0x11 | 0xa2 => 0x5b, // Ctrl -> left Command
        0xa3 => 0x5c,
        0x5b => 0xa2,
        0x5c => 0xa3,
        _ => code,
    }
}
struct Device {
    id: Id,
    screen: Screen,
    link: Option<Link>,
}

pub struct Router {
    devices: Vec<Device>,
    pub active: Id,
    pub edge: bool,
    pub hotkeys: bool,
    pub adapt_shortcuts: bool,
    swap_modifiers: bool,
    pos: (i32, i32),
    last_switch: Option<Instant>,
    local_keys: HashSet<u16>,
    hot: HashSet<u16>,
    pub warp: Option<(i32, i32)>,
}

impl Router {
    pub fn new(screen: Screen) -> Self {
        Self {
            devices: vec![Device {
                id: LOCAL,
                screen,
                link: None,
            }],
            active: LOCAL,
            edge: true,
            hotkeys: true,
            adapt_shortcuts: true,
            swap_modifiers: false,
            pos: (screen.w / 2, screen.h / 2),
            last_switch: None,
            local_keys: HashSet::new(),
            hot: HashSet::new(),
            warp: None,
        }
    }
    pub fn order(&self) -> Vec<Id> {
        self.devices.iter().map(|d| d.id).collect()
    }
    pub fn add(&mut self, id: Id, screen: Screen, link: Link) {
        self.devices.push(Device {
            id,
            screen,
            link: Some(link),
        });
    }
    pub fn reorder(&mut self, id: Id, dir: i32) {
        if let Some(i) = self.devices.iter().position(|d| d.id == id) {
            let j = i as i32 + dir;
            if (0..self.devices.len() as i32).contains(&j) {
                self.devices.swap(i, j as usize);
            }
        }
    }
    pub fn remove(&mut self, id: Id) {
        if self.active == id {
            self.home();
        }
        self.devices.retain(|d| d.id != id);
        if self.devices.len() == 1 {
            self.local_keys.clear();
            self.hot.clear();
        }
    }
    pub fn remote(&self) -> bool {
        self.active != LOCAL
    }
    fn index(&self) -> usize {
        self.devices
            .iter()
            .position(|d| d.id == self.active)
            .unwrap()
    }
    fn transmit(&self, p: Packet) -> bool {
        let Some(link) = &self.devices[self.index()].link else {
            return false;
        };
        let p = match p {
            Packet::Key(k, down) if self.swap_modifiers => Packet::Key(swap_modifier(k), down),
            other => other,
        };
        if link.dead() || link.fast.try_send(p).is_err() {
            link.close();
            return false;
        }
        true
    }
    pub fn home(&mut self) {
        if !self.remote() {
            return;
        }
        self.transmit(Packet::Focus(false));
        self.active = LOCAL;
        let screen = self.devices[self.index()].screen;
        self.pos = (screen.w / 2, screen.h / 2);
        self.warp = Some(self.pos);
        self.last_switch = Some(Instant::now());
    }
    fn switch(&mut self, dir: i32) -> bool {
        let i = self.index();
        let j = i as i32 + dir;
        if !(0..self.devices.len() as i32).contains(&j) {
            return false;
        }
        let next = &self.devices[j as usize];
        let screen = next.screen;
        let y = (self.pos.1 as i64 * (screen.h - 1) as i64 / (self.devices[i].screen.h - 1) as i64)
            as i32;
        if self.remote() {
            self.transmit(Packet::Focus(false));
        }
        self.active = next.id;
        // Latch until focus changes, so a settings change cannot strand a held key.
        self.swap_modifiers = self.adapt_shortcuts
            && next
                .link
                .as_ref()
                .and_then(|link| link.platform)
                .is_some_and(|os| os != LOCAL_PLATFORM);
        self.pos = (
            if dir > 0 { 4 } else { screen.w - 5 },
            y.clamp(0, screen.h - 1),
        );
        self.last_switch = Some(Instant::now());
        if self.remote() {
            if i == self.devices.iter().position(|d| d.id == LOCAL).unwrap() {
                let local = self.devices[i].screen;
                self.warp = Some((local.w / 2, local.h / 2));
            }
            if !self.transmit(Packet::Focus(true))
                || !self.transmit(Packet::Move(self.pos.0, self.pos.1))
            {
                self.home();
            }
        } else {
            self.warp = Some(self.pos);
        }
        true
    }

    // Local events use desktop coordinates. Remote movement uses the delta from the pinned pointer.
    pub fn motion(&mut self, x: i32, y: i32, dx: i32, dy: i32) -> bool {
        let remote = self.remote();
        let size = self.devices[self.index()].screen;
        let (nx, ny) = if remote {
            (self.pos.0.saturating_add(dx), self.pos.1.saturating_add(dy))
        } else {
            (x, y)
        };
        self.pos = (nx.clamp(0, size.w - 1), ny.clamp(0, size.h - 1));
        let ready = self
            .last_switch
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(180));
        if self.edge && ready && self.local_keys.is_empty() {
            let dir = if nx <= 0 && dx < 0 {
                -1
            } else if nx >= size.w - 1 && dx > 0 {
                1
            } else {
                0
            };
            if dir != 0 && self.switch(dir) {
                return true;
            }
        }
        if remote && !self.transmit(Packet::Move(self.pos.0, self.pos.1)) {
            self.home();
        }
        remote
    }
    pub fn input(&mut self, p: Packet) -> bool {
        if self.devices.len() == 1 {
            return false;
        }
        let held = match p {
            Packet::Key(k, down) => {
                if self.hot.contains(&k) {
                    if !down {
                        self.hot.remove(&k);
                    }
                    return true;
                }
                if down
                    && (self.hotkeys || (k == HOME && self.remote()))
                    && self.devices.len() > 1
                    && matches!(k, PREV | NEXT | HOME)
                {
                    self.hot.insert(k);
                    if k == HOME {
                        self.home()
                    } else {
                        self.switch(if k == PREV { -1 } else { 1 });
                    }
                    return true;
                }
                Some((k, down))
            }
            Packet::Button(b, down) => Some((256 + b as u16, down)),
            _ => None,
        };
        if let Some((k, down)) = held {
            if !down && self.local_keys.remove(&k) {
                return false;
            }
            if down && !self.remote() {
                self.local_keys.insert(k);
            }
        }
        if !self.remote() {
            return false;
        }
        if !self.transmit(p) {
            self.home();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::unbounded;
    use std::sync::atomic::AtomicBool;
    fn setup() -> (Router, crossbeam_channel::Receiver<Packet>) {
        let mut r = Router::new(Screen { w: 100, h: 101 });
        let (tx, rx) = unbounded();
        r.add(
            1,
            Screen { w: 200, h: 201 },
            Link {
                platform: None,
                fast: tx.clone(),
                normal: tx,
                closed: Arc::new(AtomicBool::new(false)),
            },
        );
        (r, rx)
    }
    #[test]
    fn cross_platform_copy_paste_and_releases() {
        use crate::wire::Platform;
        let other = if LOCAL_PLATFORM == Platform::Windows {
            Platform::Mac
        } else {
            Platform::Windows
        };
        for (platform, adapt, swap) in [
            (Some(other), true, true),
            (Some(other), false, false),
            (Some(LOCAL_PLATFORM), true, false),
            (None, true, false),
        ] {
            let (mut r, rx) = setup();
            r.devices[1].link.as_mut().unwrap().platform = platform;
            r.adapt_shortcuts = adapt;
            r.motion(99, 50, 1, 0);
            rx.try_iter().for_each(drop);
            for (modifier, target) in [(0xa2, 0x5b), (0xa3, 0x5c), (0x5b, 0xa2), (0x5c, 0xa3)] {
                for key in [67, 86, 88, 65, 90] {
                    for (k, down) in [
                        (modifier, true),
                        (key, true),
                        (key, false),
                        (modifier, false),
                    ] {
                        assert!(r.input(Packet::Key(k, down)));
                        let expected = if swap && k == modifier { target } else { k };
                        assert_eq!(rx.try_recv().unwrap(), Packet::Key(expected, down));
                    }
                }
            }
        }
    }
    #[test]
    fn edge_maps_height_and_keyboard_follows() {
        let (mut r, rx) = setup();
        assert!(!r.input(Packet::Key(65, true)));
        assert!(rx.is_empty());
        r.input(Packet::Key(65, false));
        assert!(r.motion(99, 50, 1, 0));
        assert_eq!(rx.recv().unwrap(), Packet::Focus(true));
        assert_eq!(rx.recv().unwrap(), Packet::Move(4, 100));
        assert!(r.input(Packet::Key(65, true)));
        assert_eq!(rx.recv().unwrap(), Packet::Key(65, true));
        r.last_switch = None;
        r.motion(0, 0, -12, 0);
        assert_eq!(rx.recv().unwrap(), Packet::Focus(false));
        assert_eq!(r.warp, Some((95, 50)));
        assert!(!r.remote());
    }
    #[test]
    fn shortcut_reorder_and_disconnect() {
        let (mut r, _rx) = setup();
        r.reorder(1, -1);
        assert_eq!(r.order(), vec![1, 0]);
        assert!(r.input(Packet::Key(PREV, true)));
        assert_eq!(r.active, 1);
        r.remove(1);
        assert_eq!(r.active, LOCAL);
        assert!(!r.input(Packet::Key(65, true)));
    }
    #[test]
    fn three_computers_do_not_share_keyboard_focus() {
        let (mut r, first) = setup();
        let (tx, second) = unbounded();
        r.add(
            2,
            Screen { w: 300, h: 301 },
            Link {
                platform: None,
                fast: tx.clone(),
                normal: tx,
                closed: Arc::new(AtomicBool::new(false)),
            },
        );
        r.edge = false;
        r.motion(99, 50, 1, 0);
        assert!(!r.remote());
        for _ in 0..2 {
            r.input(Packet::Key(NEXT, true));
            r.input(Packet::Key(NEXT, false));
        }
        assert_eq!(r.active, 2);
        r.input(Packet::Key(66, true));
        r.hotkeys = false;
        r.input(Packet::Key(HOME, true));
        assert_eq!(r.active, LOCAL);
        assert_eq!(
            first.try_iter().collect::<Vec<_>>(),
            vec![
                Packet::Focus(true),
                Packet::Move(4, 100),
                Packet::Focus(false)
            ]
        );
        assert_eq!(
            second.try_iter().collect::<Vec<_>>(),
            vec![
                Packet::Focus(true),
                Packet::Move(4, 150),
                Packet::Key(66, true),
                Packet::Focus(false)
            ]
        );
    }
    #[test]
    fn send_failure_returns_control() {
        let (mut r, rx) = setup();
        r.input(Packet::Key(NEXT, true));
        drop(rx);
        r.input(Packet::Wheel(0, 120));
        assert!(!r.remote());
    }
}
