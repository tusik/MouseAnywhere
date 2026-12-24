use crate::desktop::Desktop;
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

pub type Cell = (i32, i32);

// An offline computer can leave a gap. Keep the original coordinates for
// both directions of the conversion so that editing another screen does not
// permanently move a neighbor into that gap.
pub struct Axis {
    coordinates: Vec<i32>,
    origin: i32,
}

impl Axis {
    pub fn new(values: impl Iterator<Item = i32>) -> Self {
        let mut coordinates: Vec<_> = values.chain([0]).collect();
        coordinates.sort_unstable();
        coordinates.dedup();
        let origin = coordinates.binary_search(&0).unwrap() as i32;
        Self {
            coordinates,
            origin,
        }
    }

    fn live(&self, value: i32) -> i32 {
        self.coordinates.binary_search(&value).unwrap() as i32 - self.origin
    }

    pub fn saved(&self, value: i32) -> i32 {
        let i = self.origin + value;
        let nearest = i.clamp(0, self.coordinates.len() as i32 - 1);
        self.coordinates[nearest as usize].saturating_add(i - nearest)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Direction {
    Left,
    #[default]
    Right,
    Up,
    Down,
}

impl Direction {
    pub const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Up, Self::Down];

    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Up => Self::Down,
            Self::Down => Self::Up,
        }
    }

    pub fn adjacent(self, (x, y): Cell) -> Cell {
        match self {
            Self::Left => (x - 1, y),
            Self::Right => (x + 1, y),
            Self::Up => (x, y - 1),
            Self::Down => (x, y + 1),
        }
    }

    fn entry(
        self,
        incoming: Direction,
        (x, y): (i32, i32),
        from: Screen,
        to: &Desktop,
        range: EdgeRange,
    ) -> Option<(i32, i32)> {
        let (offset, span) = match self {
            Self::Left | Self::Right => (y, from.h - 1),
            Self::Up | Self::Down => (x, from.w - 1),
        };
        let target = match incoming {
            Self::Left | Self::Right => to.size.h - 1,
            Self::Up | Self::Down => to.size.w - 1,
        };
        if !range.pixels(span).contains(&offset) {
            return None;
        }
        let span = i64::from(span.max(1));
        let mapped = ((i64::from(offset) * i64::from(target) + span / 2) / span) as i32;
        // Pixel rounding on different displays must not put the cursor outside the return area.
        let bounds = range.pixels(target);
        let mapped = mapped.clamp(*bounds.start(), *bounds.end());
        Some(to.entry(incoming, mapped))
    }
}

// The empty identity denotes the controller, as in DeviceView. Store a pair
// once so that both directions always agree, even when a peer is offline.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScreenEdge {
    pub device: String,
    pub side: Direction,
}

impl ScreenEdge {
    fn matches(&self, device: &str, side: Direction) -> bool {
        self.device == device && self.side == side
    }
}

#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EdgeRules {
    pairs: Vec<[ScreenEdge; 2]>,
    disabled: Vec<ScreenEdge>,
}

impl EdgeRules {
    pub fn paired(&self, device: &str, side: Direction) -> Option<&ScreenEdge> {
        self.pairs.iter().find_map(|[a, b]| {
            if a.matches(device, side) {
                Some(b)
            } else if b.matches(device, side) {
                Some(a)
            } else {
                None
            }
        })
    }

    pub fn disabled(&self, device: &str, side: Direction) -> bool {
        self.disabled.iter().any(|edge| edge.matches(device, side))
    }

    pub fn clear(&mut self, edge: &ScreenEdge) {
        self.pairs.retain(|pair| !pair.contains(edge));
        self.disabled.retain(|e| e != edge);
    }

    pub fn disable(&mut self, edge: ScreenEdge) {
        self.clear(&edge);
        self.disabled.push(edge);
    }

    pub fn pair(&mut self, a: ScreenEdge, b: ScreenEdge) {
        if a.device == b.device {
            return;
        }
        self.clear(&a);
        self.clear(&b);
        self.pairs.retain(|[x, y]| {
            !(x.device == a.device && y.device == b.device
                || x.device == b.device && y.device == a.device)
        });
        self.pairs.push([a, b]);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EdgeRange {
    pub start: u8,
    pub end: u8,
}

impl EdgeRange {
    pub const FULL: Self = Self { start: 0, end: 100 };

    pub(crate) fn pixels(self, span: i32) -> std::ops::RangeInclusive<i32> {
        let pixel = |percent: u8| (span * i32::from(percent) + 50) / 100;
        pixel(self.start)..=pixel(self.end)
    }
}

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
    identity: String,
    cell: Cell,
    desktop: Desktop,
    link: Option<Link>,
}

pub struct Router {
    devices: Vec<Device>,
    rules: EdgeRules,
    pub active: Id,
    pub edge: bool,
    pub edge_range: EdgeRange,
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
    pub fn new(desktop: impl Into<Desktop>) -> Self {
        let desktop = desktop.into();
        let pos = desktop.center();
        Self {
            devices: vec![Device {
                id: LOCAL,
                identity: String::new(),
                cell: (0, 0),
                desktop,
                link: None,
            }],
            rules: EdgeRules::default(),
            active: LOCAL,
            edge: true,
            edge_range: EdgeRange::FULL,
            hotkeys: true,
            adapt_shortcuts: true,
            swap_modifiers: false,
            pos,
            last_switch: None,
            local_keys: HashSet::new(),
            hot: HashSet::new(),
            warp: None,
        }
    }
    pub fn layout(&self) -> Vec<(Id, Cell)> {
        self.devices.iter().map(|d| (d.id, d.cell)).collect()
    }
    // Saved coordinates are relative to the controller. Temporarily skip rows
    // and columns occupied only by offline peers, without changing the saved map.
    pub fn restore(&mut self, positions: &[(Id, Cell)]) {
        let col = Axis::new(positions.iter().map(|(_, cell)| cell.0));
        let row = Axis::new(positions.iter().map(|(_, cell)| cell.1));
        for d in &mut self.devices {
            let (x, y) = positions
                .iter()
                .find(|p| p.0 == d.id)
                .map_or((0, 0), |p| p.1);
            d.cell = (col.live(x), row.live(y));
        }
        if self.remote() && !self.reachable().contains(&self.active) {
            self.home();
        }
    }
    pub fn set_edges(&mut self, rules: EdgeRules) {
        self.rules = rules;
        if self.remote() && !self.reachable().contains(&self.active) {
            self.home();
        }
    }

    fn destination(&self, source: &Device, side: Direction) -> Option<(&Device, Direction)> {
        let key = &source.identity;
        if self.rules.disabled(key, side) {
            return None;
        }
        if let Some(other) = self.rules.paired(key, side) {
            // Never substitute another computer for an offline, explicitly chosen target.
            let target = self
                .devices
                .iter()
                .find(|d| d.identity == other.device && d.id != source.id)?;
            return Some((target, other.side));
        }
        let cell = side.adjacent(source.cell);
        let target = self.devices.iter().find(|d| d.cell == cell)?;
        let incoming = side.opposite();
        if self.rules.disabled(&target.identity, incoming)
            || self.rules.paired(&target.identity, incoming).is_some()
            || self.rules.pairs.iter().any(|[a, b]| {
                (a.device == *key && b.device == target.identity)
                    || (b.device == *key && a.device == target.identity)
            })
        {
            return None;
        }
        Some((target, incoming))
    }

    pub fn routes(&self) -> Vec<(Id, Direction, Id, Direction)> {
        let mut routes = Vec::new();
        for source in &self.devices {
            for side in Direction::ALL {
                if let Some((target, incoming)) = self.destination(source, side) {
                    routes.push((source.id, side, target.id, incoming));
                }
            }
        }
        routes
    }

    pub fn reachable(&self) -> Vec<Id> {
        let mut reached = vec![LOCAL];
        let mut i = 0;
        while i < reached.len() {
            let source = self.devices.iter().find(|d| d.id == reached[i]).unwrap();
            for side in Direction::ALL {
                if let Some((d, _)) = self.destination(source, side) {
                    if !reached.contains(&d.id) {
                        reached.push(d.id);
                    }
                }
            }
            i += 1;
        }
        reached
    }
    pub fn add(&mut self, id: Id, identity: String, desktop: impl Into<Desktop>, link: Link) {
        let mut cell = self.devices[0].cell;
        while self.devices.iter().any(|d| d.cell == cell) {
            cell = Direction::Right.adjacent(cell);
        }
        self.devices.push(Device {
            id,
            identity,
            cell,
            desktop: desktop.into(),
            link: Some(link),
        });
    }
    pub fn place(&mut self, id: Id, anchor: Id, dir: Direction) {
        if id == LOCAL || id == anchor {
            return;
        }
        let Some(i) = self.devices.iter().position(|d| d.id == id) else {
            return;
        };
        let Some(base) = self.devices.iter().find(|d| d.id == anchor) else {
            return;
        };
        let target = dir.adjacent(base.cell);
        let old = self.devices[i].cell;
        if let Some(other) = self.devices.iter_mut().find(|d| d.cell == target) {
            other.cell = old;
        }
        self.devices[i].cell = target;
        self.close_gap(old);
    }

    // Collapse a vacated row or column without breaking existing adjacencies.
    fn close_gap(&mut self, (x, y): Cell) {
        let empty_col = !self.devices.iter().any(|d| d.cell.0 == x);
        let empty_row = !self.devices.iter().any(|d| d.cell.1 == y);
        for d in &mut self.devices {
            if empty_col && d.cell.0 > x {
                d.cell.0 -= 1;
            }
            if empty_row && d.cell.1 > y {
                d.cell.1 -= 1;
            }
        }
        if self.remote() && !self.reachable().contains(&self.active) {
            self.home();
        }
    }
    pub fn reset_layout(&mut self) {
        for (i, device) in self.devices.iter_mut().enumerate() {
            device.cell = (i as i32, 0);
        }
    }
    pub fn remove(&mut self, id: Id) {
        if self.active == id {
            self.home();
        }
        if let Some(i) = self.devices.iter().position(|d| d.id == id && id != LOCAL) {
            let removed = self.devices.remove(i);
            self.close_gap(removed.cell);
        }
        if self.devices.len() == 1 {
            self.local_keys.clear();
            self.hot.clear();
        }
    }
    pub fn remote(&self) -> bool {
        self.active != LOCAL
    }
    #[cfg(target_os = "linux")]
    pub fn has_peers(&self) -> bool {
        self.devices.len() > 1
    }
    #[cfg(target_os = "linux")]
    pub fn release_hotkeys(&mut self) {
        self.hot.clear();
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
        let local = &self.devices[self.index()].desktop;
        self.pos = local.center();
        self.warp = Some(local.native(self.pos));
        self.last_switch = Some(Instant::now());
    }
    fn switch(&mut self, dir: Direction, range: EdgeRange) -> bool {
        let i = self.index();
        let Some((next, incoming)) = self.destination(&self.devices[i], dir) else {
            return false;
        };
        let Some(entry) = dir.entry(
            incoming,
            self.pos,
            self.devices[i].desktop.size,
            &next.desktop,
            range,
        ) else {
            return false;
        };
        if self.remote() {
            self.transmit(Packet::Focus(false));
        }
        let next_id = next.id;
        // Latch until focus changes, so a settings change cannot strand a held key.
        self.swap_modifiers = self.adapt_shortcuts
            && next
                .link
                .as_ref()
                .and_then(|link| link.platform)
                .is_some_and(|os| os != LOCAL_PLATFORM);
        self.active = next_id;
        self.pos = entry;
        self.last_switch = Some(Instant::now());
        if self.remote() {
            if self.devices[i].id == LOCAL {
                let local = &self.devices[i].desktop;
                self.warp = Some(local.native(local.center()));
            }
            if !self.transmit(Packet::Focus(true))
                || !self.transmit(Packet::Move(self.pos.0, self.pos.1))
            {
                self.home();
            }
        } else {
            self.warp = Some(self.devices[0].desktop.native(self.pos));
        }
        true
    }

    // Local events use desktop coordinates. Remote movement uses the delta from the pinned pointer.
    pub fn motion(&mut self, x: i32, y: i32, dx: i32, dy: i32) -> bool {
        let remote = self.remote();
        let desktop = &self.devices[self.index()].desktop;
        let proposed = if remote {
            (self.pos.0.saturating_add(dx), self.pos.1.saturating_add(dy))
        } else {
            desktop.relative((x, y))
        };
        self.pos = desktop.motion(self.pos, proposed);
        let ready = self
            .last_switch
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(180));
        if self.edge && ready && self.local_keys.is_empty() {
            use Direction::*;
            let horizontal = if dx < 0 { Left } else { Right };
            let vertical = if dy < 0 { Up } else { Down };
            // The next pixel across a shared seam still belongs to this computer.
            let mut edges = [
                (
                    horizontal,
                    dx != 0 && !desktop.contains(horizontal.adjacent(self.pos)),
                ),
                (
                    vertical,
                    dy != 0 && !desktop.contains(vertical.adjacent(self.pos)),
                ),
            ];
            // At a corner prefer the stronger movement, then try the other edge.
            if dy.unsigned_abs() > dx.unsigned_abs() {
                edges.swap(0, 1);
            }
            for (dir, crossed) in edges {
                if crossed && self.switch(dir, self.edge_range) {
                    return true;
                }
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
                        let dir = if k == PREV {
                            Direction::Left
                        } else {
                            Direction::Right
                        };
                        self.switch(dir, EdgeRange::FULL);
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

    fn add_peer(
        r: &mut Router,
        id: Id,
        screen: impl Into<Desktop>,
    ) -> crossbeam_channel::Receiver<Packet> {
        let (tx, rx) = unbounded();
        r.add(
            id,
            id.to_string(),
            screen,
            Link {
                layout_sync: false,
                platform: None,
                fast: tx.clone(),
                normal: tx,
                closed: Arc::new(AtomicBool::new(false)),
            },
        );
        rx
    }

    fn setup() -> (Router, crossbeam_channel::Receiver<Packet>) {
        let mut r = Router::new(Screen { w: 100, h: 101 });
        let rx = add_peer(&mut r, 1, Screen { w: 200, h: 201 });
        (r, rx)
    }

    fn edge(device: &str, side: Direction) -> ScreenEdge {
        ScreenEdge {
            device: device.into(),
            side,
        }
    }

    // Portrait display left of (and extending above and below) the primary.
    fn stepped_desktop() -> Desktop {
        use crate::desktop::Monitor;
        Desktop::from_monitors(vec![
            Monitor {
                left: -100,
                top: -20,
                right: 0,
                bottom: 180,
            },
            Monitor {
                left: 0,
                top: 0,
                right: 200,
                bottom: 100,
            },
        ])
        .unwrap()
    }

    #[test]
    fn only_the_actual_bottom_of_each_monitor_switches_and_maps_back() {
        let mut r = Router::new(stepped_desktop());
        let rx = add_peer(&mut r, 1, Screen { w: 300, h: 200 });
        r.place(1, LOCAL, Direction::Down);
        for y in [99, 100, 150, 178] {
            assert!(!r.motion(-50, y, 0, 1));
        }
        for (x, bottom) in [(-50, 179), (50, 99)] {
            r.last_switch = None;
            assert!(r.motion(x, bottom, 0, 1));
            assert_eq!(r.warp.take(), Some((100, 50)));
            assert_eq!(rx.try_recv(), Ok(Packet::Focus(true)));
            assert_eq!(rx.try_recv(), Ok(Packet::Move(x + 100, 4)));
            r.last_switch = None;
            r.motion(0, 0, 0, -8);
            assert_eq!(rx.try_recv(), Ok(Packet::Focus(false)));
            assert_eq!(r.warp.take(), Some((x, bottom - 4)));
        }
    }

    #[test]
    fn shared_seam_is_local_and_range_spans_the_whole_desktop() {
        let mut r = Router::new(stepped_desktop());
        let _right = add_peer(&mut r, 1, Screen { w: 300, h: 200 });
        let _left = add_peer(&mut r, 2, Screen { w: 300, h: 200 });
        r.place(2, LOCAL, Direction::Left);
        assert!(!r.motion(-1, 50, 1, 0));
        assert!(!r.motion(0, 50, -1, 0));
        assert!(r.motion(-1, 120, 1, 0)); // exposed part of the same side
        r.home();
        r.last_switch = None;
        r.place(1, LOCAL, Direction::Down);
        r.edge_range = EdgeRange { start: 25, end: 75 };
        assert!(!r.motion(-26, 179, 0, 1));
        assert!(!r.motion(125, 99, 0, 1));
        assert!(r.motion(-25, 179, 0, 1));
    }

    #[test]
    fn remote_deltas_cross_the_seam_but_stop_at_the_shorter_bottom() {
        let mut r = Router::new(Screen { w: 300, h: 200 });
        let rx = add_peer(&mut r, 1, stepped_desktop());
        r.place(1, LOCAL, Direction::Down);
        assert!(r.motion(50, 199, 0, 1));
        assert_eq!(rx.try_iter().last(), Some(Packet::Move(50, 4)));
        r.last_switch = None;
        r.motion(0, 0, 0, 146);
        assert_eq!(rx.try_recv(), Ok(Packet::Move(50, 150)));
        r.motion(0, 0, 100, 0);
        assert_eq!(rx.try_recv(), Ok(Packet::Move(99, 150)));
        r.motion(0, 0, 51, -60);
        assert_eq!(rx.try_recv(), Ok(Packet::Move(150, 90)));
        r.motion(0, 0, 0, 50);
        assert_eq!(rx.try_recv(), Ok(Packet::Move(150, 119)));
        r.motion(0, 0, 0, -100);
        assert_eq!(r.active, LOCAL);
        assert_eq!(r.warp, Some((150, 195)));
    }

    #[test]
    fn custom_entry_maps_between_different_axes_and_back() {
        use Direction::*;
        let (mut r, rx) = setup();
        let mut rules = EdgeRules::default();
        rules.pair(edge("", Right), edge("1", Up));
        r.set_edges(rules);
        r.edge_range = EdgeRange { start: 25, end: 75 };
        assert!(!r.motion(99, 24, 1, 0));
        assert!(r.motion(99, 25, 1, 0));
        assert_eq!(rx.try_recv(), Ok(Packet::Focus(true)));
        assert_eq!(rx.try_recv(), Ok(Packet::Move(50, 4)));
        r.last_switch = None;
        r.motion(0, 0, 0, -5);
        assert_eq!(r.active, LOCAL);
        assert_eq!(r.warp, Some((95, 25)));
        assert_eq!(rx.try_recv(), Ok(Packet::Focus(false)));
    }

    #[test]
    fn custom_pair_replaces_implicit_route_and_conflicting_return_edge() {
        use Direction::*;
        let (mut r, _first) = setup();
        let _second = add_peer(&mut r, 2, Screen { w: 200, h: 201 });
        let mut rules = EdgeRules::default();
        rules.pair(edge("", Left), edge("1", Left));
        r.set_edges(rules.clone());
        assert!(!r.motion(99, 50, 2, 0));
        assert!(r.routes().contains(&(1, Left, LOCAL, Left)));
        rules.pair(edge("", Up), edge("2", Left));
        r.set_edges(rules.clone());
        assert!(!r.routes().contains(&(1, Right, 2, Left)));
        assert!(r.motion(50, 0, 0, -2));
        assert_eq!(r.active, 2);
        rules.disable(edge("", Up));
        r.set_edges(rules);
        r.home();
        r.last_switch = None;
        assert!(!r.motion(50, 0, 0, -2));
        assert!(r.routes().contains(&(1, Right, 2, Left)));
    }

    #[test]
    fn disabled_edge_blocks_both_directions_until_cleared() {
        let (mut r, _first) = setup();
        let mut rules = EdgeRules::default();
        let right = edge("", Direction::Right);
        rules.disable(right.clone());
        r.set_edges(rules.clone());
        assert!(r.routes().is_empty());
        assert!(!r.motion(99, 50, 1, 0));
        rules.clear(&right);
        r.set_edges(rules);
        assert!(r.motion(99, 50, 1, 0));
    }

    #[test]
    fn all_edges_enter_opposite_side_and_return_at_same_fraction() {
        use Direction::*;
        for (dir, (x, y), (dx, dy), entry, back) in [
            (Left, (0, 25), (-1, 0), (195, 50), (4, 25)),
            (Right, (99, 25), (1, 0), (4, 50), (95, 25)),
            (Up, (75, 0), (0, -1), (151, 196), (75, 4)),
            (Down, (75, 100), (0, 1), (151, 4), (75, 96)),
        ] {
            let (mut r, rx) = setup();
            r.place(1, LOCAL, dir);
            assert!(!r.motion(x, y, -dx, -dy));
            assert!(r.motion(x, y, dx, dy));
            assert_eq!(rx.try_recv(), Ok(Packet::Focus(true)));
            assert_eq!(rx.try_recv(), Ok(Packet::Move(entry.0, entry.1)));
            r.motion(0, 0, -dx * 8, -dy * 8);
            assert_eq!(r.active, 1); // cooldown
            r.last_switch = None;
            r.motion(0, 0, -dx, -dy);
            assert_eq!(r.active, LOCAL);
            assert_eq!(r.warp, Some(back));
            assert_eq!(rx.try_iter().last(), Some(Packet::Focus(false)));
        }
    }

    #[test]
    fn range_is_inclusive_and_applies_on_both_screens() {
        let (mut r, _rx) = setup();
        r.edge_range = EdgeRange { start: 25, end: 75 };
        assert!(!r.motion(99, 24, 1, 0));
        assert!(!r.motion(99, 76, 1, 0));
        assert!(r.motion(99, 75, 1, 0));
        r.last_switch = None;
        r.motion(0, 0, -6, 1);
        assert!(r.remote());
        r.motion(0, 0, -1, -101);
        assert_eq!(r.warp, Some((95, 25)));

        r.place(1, LOCAL, Direction::Up);
        r.last_switch = None;
        assert!(!r.motion(24, 0, 0, -1));
        assert!(!r.motion(99, 50, 1, 0));
        r.input(Packet::Button(0, true));
        assert!(!r.motion(25, 0, 0, -1));
        r.input(Packet::Button(0, false));
        r.edge = false;
        assert!(!r.motion(25, 0, 0, -1));
        r.edge = true;
        assert!(r.motion(25, 0, 0, -1));
    }

    #[test]
    fn rounding_keeps_the_cursor_in_the_return_range() {
        let mut r = Router::new(Screen { w: 1366, h: 768 });
        let rx = add_peer(&mut r, 1, Screen { w: 1920, h: 1080 });
        r.place(1, LOCAL, Direction::Down);
        r.edge_range = EdgeRange { start: 25, end: 75 };
        assert!(r.motion(341, 767, 0, 1));
        assert_eq!(rx.try_iter().last(), Some(Packet::Move(480, 4)));
        r.last_switch = None;
        r.motion(0, 0, 0, -6);
        assert_eq!(r.warp, Some((341, 763)));
    }

    #[test]
    fn corners_prefer_stronger_motion_and_fall_back_to_a_neighbor() {
        let (mut r, _first) = setup();
        let _second = add_peer(&mut r, 2, Screen { w: 180, h: 110 });
        r.place(2, LOCAL, Direction::Up);
        for (dx, dy, target) in [(1, -2, 2), (3, -1, 1), (1, -1, 1)] {
            r.last_switch = None;
            r.motion(99, 0, dx, dy);
            assert_eq!(r.active, target);
            r.home();
        }
        r.remove(1);
        r.last_switch = None;
        assert!(r.motion(99, 0, 3, -1));
        assert_eq!(r.active, 2);
    }

    #[test]
    fn remote_turn_and_loss_of_path_home() {
        let (mut r, first) = setup();
        let second = add_peer(&mut r, 2, Screen { w: 399, h: 301 });
        r.place(2, 1, Direction::Down);
        assert!(!r.motion(50, 100, 0, 1)); // diagonal only
        assert!(r.motion(99, 50, 1, 0));
        r.last_switch = None;
        r.motion(0, 0, 46, 105);
        assert_eq!(r.active, 2);
        assert_eq!(first.try_iter().last(), Some(Packet::Focus(false)));
        assert_eq!(second.try_recv(), Ok(Packet::Focus(true)));
        assert_eq!(second.try_recv(), Ok(Packet::Move(100, 4)));
        r.remove(1);
        assert_eq!(r.active, LOCAL);
        assert_eq!(second.try_recv(), Ok(Packet::Focus(false)));
        assert_eq!(r.reachable(), vec![LOCAL]);
        r.reset_layout();
        assert_eq!(r.reachable(), vec![LOCAL, 2]);
    }

    #[test]
    fn swapping_and_removing_devices_preserves_a_horizontal_chain() {
        let (mut r, _first) = setup();
        let _second = add_peer(&mut r, 2, Screen { w: 200, h: 201 });
        r.place(2, LOCAL, Direction::Right);
        assert_eq!(r.layout(), vec![(LOCAL, (0, 0)), (1, (2, 0)), (2, (1, 0))]);
        r.remove(2);
        r.place(2, LOCAL, Direction::Up);
        r.place(1, 2, Direction::Left);
        assert!(r.motion(99, 50, 1, 0));
        assert_eq!(r.active, 1);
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
        r.place(1, LOCAL, Direction::Left);
        assert_eq!(r.devices[1].cell, (-1, 0));
        assert!(r.input(Packet::Key(PREV, true)));
        assert_eq!(r.active, 1);
        r.remove(1);
        assert_eq!(r.active, LOCAL);
        assert!(!r.input(Packet::Key(65, true)));
    }
    #[test]
    fn three_computers_do_not_share_keyboard_focus() {
        let (mut r, first) = setup();
        let second = add_peer(&mut r, 2, Screen { w: 300, h: 301 });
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
