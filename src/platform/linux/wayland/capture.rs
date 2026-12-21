use super::{
    codes,
    portal::{Portal, Response},
    Result,
};
use crate::{
    router::{Direction, EdgeRange, Shared, LOCAL},
    wire::{Packet, Screen},
};
use reis::{
    ei,
    event::{Device, EiEvent},
};
use zbus::zvariant::OwnedObjectPath;

pub type Zone = (u32, u32, i32, i32);
type Line = (i32, i32, i32, i32);

#[derive(Debug, Clone, PartialEq)]
pub struct Barrier {
    pub id: u32,
    pub line: Line,
    side: Direction,
}

struct Layout {
    zones: Vec<Zone>,
    origin: (i32, i32),
    size: Screen,
}

impl Layout {
    fn new(zones: Vec<Zone>) -> Result<Self> {
        let mut x = i32::MAX;
        let mut y = i32::MAX;
        let mut right = i32::MIN;
        let mut bottom = i32::MIN;
        for &(w, h, left, top) in &zones {
            if w == 0 || h == 0 {
                return Err("empty Wayland zone".into());
            }
            x = x.min(left);
            y = y.min(top);
            right = right.max(
                left.checked_add(w.try_into()?)
                    .ok_or("zone width overflow")?,
            );
            bottom = bottom.max(
                top.checked_add(h.try_into()?)
                    .ok_or("zone height overflow")?,
            );
        }
        let size = Screen {
            w: right.checked_sub(x).ok_or("invalid zones")?,
            h: bottom.checked_sub(y).ok_or("invalid zones")?,
        };
        if !(32..=65536).contains(&size.w) || !(32..=65536).contains(&size.h) {
            return Err("unsupported zone extent".into());
        }
        Ok(Self {
            zones,
            origin: (x, y),
            size,
        })
    }

    fn barriers(&self, sides: &[Direction], range: EdgeRange) -> Vec<Barrier> {
        use Direction::*;
        let (x, y) = self.origin;
        let horizontal = range.pixels(self.size.w - 1);
        let vertical = range.pixels(self.size.h - 1);
        let mut items = Vec::new();
        for &(w, h, left, top) in &self.zones {
            let right = left + w as i32;
            let bottom = top + h as i32;
            let x1 = left.max(x + horizontal.start());
            let x2 = (right - 1).min(x + horizontal.end());
            let y1 = top.max(y + vertical.start());
            let y2 = (bottom - 1).min(y + vertical.end());
            for &side in sides {
                // The far edge is one unit past the last pixel. The two
                // endpoints along the barrier itself are inclusive.
                let line = match side {
                    Left if left == x && y1 <= y2 => (x, y1, x, y2),
                    Right if right == x + self.size.w && y1 <= y2 => (right, y1, right, y2),
                    Up if top == y && x1 <= x2 => (x1, y, x2, y),
                    Down if bottom == y + self.size.h && x1 <= x2 => (x1, bottom, x2, bottom),
                    _ => continue,
                };
                items.push(Barrier {
                    id: items.len() as u32 + 1,
                    line,
                    side,
                });
            }
        }
        items
    }

    fn local(&self, pos: (i32, i32)) -> (f64, f64) {
        let (x, y) = (self.origin.0 + pos.0, self.origin.1 + pos.1);
        self.zones
            .iter()
            .map(|&(w, h, a, b)| (x.clamp(a, a + w as i32 - 1), y.clamp(b, b + h as i32 - 1)))
            .min_by_key(|&(a, b)| i64::from(a - x).pow(2) + i64::from(b - y).pow(2))
            .map(|(x, y)| (f64::from(x), f64::from(y)))
            .unwrap()
    }
}

impl Barrier {
    fn crossing(&self, origin: (i32, i32), cursor: Option<(f64, f64)>) -> (i32, i32, i32, i32) {
        use Direction::*;
        let (x1, y1, x2, y2) = self.line;
        let (x, y) = cursor.unwrap_or((
            f64::from(x1) + f64::from(x2 - x1) / 2.,
            f64::from(y1) + f64::from(y2 - y1) / 2.,
        ));
        let x = (x as i32).clamp(x1, x2) - origin.0;
        let y = (y as i32).clamp(y1, y2) - origin.1;
        match self.side {
            Left => (x, y, -1, 0),
            Right => (x - 1, y, 1, 0),
            Up => (x, y, 0, -1),
            Down => (x, y - 1, 0, 1),
        }
    }
}

pub struct Capture {
    pub size: Screen,
    set: u32,
    layout: Layout,
    barriers: Vec<Barrier>,
    active: Option<Option<u32>>,
    sequences: Vec<(Device, u32)>,
    fraction: (f32, f32),
    disabled_pending: usize,
}

impl Capture {
    pub async fn new(portal: &Portal) -> Result<Self> {
        let (set, zones) = portal.zones().await?;
        let layout = Layout::new(zones)?;
        Ok(Self {
            size: layout.size,
            set,
            layout,
            barriers: vec![],
            active: None,
            sequences: vec![],
            fraction: (0., 0.),
            disabled_pending: 0,
        })
    }

    fn home(&mut self, router: &Shared) {
        self.active = None;
        let mut r = router.lock().unwrap();
        r.home();
        r.release_hotkeys();
        r.warp = None;
    }

    pub fn signal(
        &mut self,
        portal: &Portal,
        signal: zbus::Message,
        router: &Shared,
    ) -> Result<()> {
        let (path, mut opts): (OwnedObjectPath, Response) = signal.body().deserialize()?;
        if !portal.ours(&path) {
            return Ok(());
        }
        let id = opts
            .remove("activation_id")
            .map(u32::try_from)
            .transpose()?;
        match signal.header().member().map(|n| n.as_str()) {
            Some("Activated") => {
                let barrier = opts
                    .remove("barrier_id")
                    .map(u32::try_from)
                    .transpose()?
                    .unwrap_or_default();
                let pos = opts
                    .remove("cursor_position")
                    .map(<(f64, f64)>::try_from)
                    .transpose()?;
                self.active = Some(id);
                self.fraction = (0., 0.);
                let mut r = router.lock().unwrap();
                if let Some(edge) = self.barriers.iter().find(|b| b.id == barrier) {
                    let (x, y, dx, dy) = edge.crossing(self.layout.origin, pos);
                    if !r.remote() {
                        r.motion(x, y, dx, dy);
                    }
                    if r.remote() {
                        r.warp = None;
                    } else {
                        r.warp = Some((x - dx, y - dy));
                    }
                }
            }
            Some("Deactivated") if id.is_none() || self.active == Some(id) => self.home(router),
            Some("Disabled") if self.disabled_pending > 0 => self.disabled_pending -= 1,
            Some("Disabled" | "ZonesChanged") => {
                return Err("capture disabled or zones changed".into())
            }
            _ => (),
        }
        Ok(())
    }

    pub fn input(&mut self, event: EiEvent, router: &Shared) {
        match event {
            EiEvent::DeviceStartEmulating(e) => {
                self.sequences.retain(|(d, _)| *d != e.device);
                self.sequences.push((e.device, e.sequence));
                return;
            }
            EiEvent::DeviceStopEmulating(_)
            | EiEvent::DeviceRemoved(_)
            | EiEvent::DevicePaused(_) => {
                self.sequences.retain(|(d, _)| Some(d) != event.device());
                return;
            }
            _ => (),
        }
        let Some(id) = self.active else {
            return;
        };
        if !self
            .sequences
            .iter()
            .any(|(d, seq)| Some(d) == event.device() && id.is_none_or(|id| id == *seq))
        {
            return;
        }
        let mut r = router.lock().unwrap();
        if !r.remote() {
            return;
        }
        let packet = match event {
            EiEvent::PointerMotion(e) => {
                let x = self.fraction.0 + e.dx;
                let y = self.fraction.1 + e.dy;
                self.fraction = (x.fract(), y.fract());
                if x.abs() >= 1. || y.abs() >= 1. {
                    r.motion(0, 0, x as i32, y as i32);
                }
                return;
            }
            EiEvent::KeyboardKey(e) => codes::vk(e.key)
                .map(|key| Packet::Key(key, e.state == ei::keyboard::KeyState::Press)),
            EiEvent::Button(e) => e
                .button
                .checked_sub(codes::BTN_LEFT)
                .filter(|&n| n < 3)
                .map(|n| Packet::Button(n as u8, e.state == ei::button::ButtonState::Press)),
            EiEvent::ScrollDiscrete(e) => {
                Some(Packet::Wheel(e.discrete_dx, e.discrete_dy.saturating_neg()))
            }
            EiEvent::ScrollDelta(e) => {
                Some(Packet::Wheel((e.dx * 12.) as i32, (-e.dy * 12.) as i32))
            }
            _ => None,
        };
        if let Some(p) = packet {
            r.input(p);
        }
    }

    pub async fn update(&mut self, portal: &Portal, router: &Shared) -> Result<()> {
        let (position, sides, range) = {
            let mut r = router.lock().unwrap();
            if r.remote() {
                return Ok(());
            }
            let sides: Vec<_> = if r.edge && r.has_peers() {
                r.routes()
                    .into_iter()
                    .filter_map(|(from, side, _, _)| (from == LOCAL).then_some(side))
                    .collect()
            } else {
                vec![]
            };
            (r.warp.take(), sides, r.edge_range)
        };
        if let Some(id) = self.active.take() {
            let pos = position.unwrap_or((self.size.w / 2, self.size.h / 2));
            portal.release(id, self.layout.local(pos)).await?;
            router.lock().unwrap().release_hotkeys();
        }
        let items = self.layout.barriers(&sides, range);
        if items != self.barriers {
            if !self.barriers.is_empty() {
                portal.enable(false).await?;
                self.disabled_pending += 1;
            }
            if !items.is_empty() {
                portal.barriers(self.set, &items).await?;
                portal.enable(true).await?;
            }
            self.barriers = items;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outer_edges_use_logical_coordinates_and_clamp_overshoot() {
        let layout = Layout::new(vec![(800, 600, -800, 0), (1200, 800, 0, 0)]).unwrap();
        assert_eq!(layout.size, Screen { w: 2000, h: 800 });
        let barriers = layout.barriers(
            &[Direction::Left, Direction::Right],
            EdgeRange { start: 25, end: 75 },
        );
        assert_eq!(barriers.len(), 2);
        assert_eq!(barriers[0].line, (-800, 200, -800, 599));
        assert_eq!(barriers[1].line, (1200, 200, 1200, 599));
        assert_eq!(
            barriers[1].crossing(layout.origin, Some((1218., 435.))),
            (1999, 435, 1, 0)
        );
        assert_eq!(layout.local((3, 780)), (-797., 599.));
        assert!(layout.barriers(&[], EdgeRange::FULL).is_empty());
    }

    #[test]
    fn vertical_edges_and_invalid_zones() {
        let layout = Layout::new(vec![(800, 600, 10, -300)]).unwrap();
        let items = layout.barriers(&[Direction::Up, Direction::Down], EdgeRange::FULL);
        assert_eq!(
            items[0].crossing(layout.origin, Some((15., -305.))),
            (5, 0, 0, -1)
        );
        assert_eq!(items[1].line, (10, 300, 809, 300));
        assert!(Layout::new(vec![]).is_err());
        assert!(Layout::new(vec![(100, 100, i32::MAX, 0)]).is_err());
    }
}
