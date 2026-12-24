use crate::{router::Direction, wire::Screen};
use serde::{Deserialize, Serialize};

// Right and bottom are exclusive, as in a Win32 RECT.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Monitor {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Monitor {
    fn contains(self, (x, y): (i32, i32)) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    fn clamp(self, (x, y): (i32, i32)) -> (i32, i32) {
        (
            x.clamp(self.left, self.right - 1),
            y.clamp(self.top, self.bottom - 1),
        )
    }
}

#[derive(Clone, Debug)]
pub struct Desktop {
    pub size: Screen,
    // Only native events and pointer warps use this offset. Routing and
    // packets use coordinates relative to the entire desktop's top left.
    origin: (i32, i32),
    pub monitors: Vec<Monitor>,
}

impl From<Screen> for Desktop {
    fn from(size: Screen) -> Self {
        Self {
            size,
            origin: (0, 0),
            monitors: vec![Monitor {
                left: 0,
                top: 0,
                right: size.w,
                bottom: size.h,
            }],
        }
    }
}

impl Desktop {
    pub fn from_monitors(mut monitors: Vec<Monitor>) -> Option<Self> {
        let x = monitors.iter().map(|m| m.left).min()?;
        let y = monitors.iter().map(|m| m.top).min()?;
        let mut size = Screen { w: 0, h: 0 };
        for m in &mut monitors {
            if m.left >= m.right || m.top >= m.bottom {
                return None;
            }
            m.left = m.left.checked_sub(x)?;
            m.right = m.right.checked_sub(x)?;
            m.top = m.top.checked_sub(y)?;
            m.bottom = m.bottom.checked_sub(y)?;
            size.w = size.w.max(m.right);
            size.h = size.h.max(m.bottom);
        }
        Some(Self {
            size,
            origin: (x, y),
            monitors,
        })
    }

    pub fn relative(&self, (x, y): (i32, i32)) -> (i32, i32) {
        (
            x.saturating_sub(self.origin.0),
            y.saturating_sub(self.origin.1),
        )
    }

    pub fn native(&self, (x, y): (i32, i32)) -> (i32, i32) {
        (x + self.origin.0, y + self.origin.1)
    }

    pub fn contains(&self, pos: (i32, i32)) -> bool {
        self.monitors.iter().any(|m| m.contains(pos))
    }

    pub fn center(&self) -> (i32, i32) {
        // Pin the pointer well inside a display, even on an L-shaped desktop.
        let origin = self.relative((0, 0));
        let m = self
            .monitors
            .iter()
            .find(|m| m.contains(origin))
            .unwrap_or(&self.monitors[0]);
        (m.left.midpoint(m.right), m.top.midpoint(m.bottom))
    }

    pub fn motion(&self, previous: (i32, i32), pos: (i32, i32)) -> (i32, i32) {
        if self.contains(pos) {
            return pos;
        }
        // A delta into a gap must stop at the current monitor, not jump
        // sideways onto a different display just because it's closer.
        self.monitors
            .iter()
            .find(|m| m.contains(previous))
            .unwrap_or(&self.monitors[0])
            .clamp(pos)
    }

    // Find the outermost monitor at the mapped column or row. On a stepped
    // edge the inset must be measured from that monitor's actual boundary.
    pub fn entry(&self, side: Direction, offset: i32) -> (i32, i32) {
        use Direction::*;
        let m = self
            .monitors
            .iter()
            .min_by_key(|m| {
                let (start, end, edge) = match side {
                    Left => (m.top, m.bottom, m.left),
                    Right => (m.top, m.bottom, -m.right),
                    Up => (m.left, m.right, m.top),
                    Down => (m.left, m.right, -m.bottom),
                };
                (offset.abs_diff(offset.clamp(start, end - 1)), edge)
            })
            .unwrap();
        m.clamp(match side {
            Left => (m.left + 4, offset),
            Right => (m.right - 5, offset),
            Up => (offset, m.top + 4),
            Down => (offset, m.bottom - 5),
        })
    }
}
