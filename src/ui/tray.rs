use super::{App, Locale, Message, Page, View, CURSOR_POINTS, INK, LIME};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::MenuHandle;
#[cfg(not(target_os = "linux"))]
mod native;
#[cfg(not(target_os = "linux"))]
use native::MenuHandle;

struct Labels {
    title: String,
    show: &'static str,
    stop: &'static str,
    quit: &'static str,
    running: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Show,
    Stop,
    Quit,
}

pub(super) struct Tray {
    menu: MenuHandle,
    labels: Option<(Locale, bool, Option<Message>)>,
    offers: Vec<crate::wire::Id>,
}

impl Tray {
    pub(super) fn new(
        send: impl Fn(Action) + Clone + Send + Sync + 'static,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self {
            menu: MenuHandle::new(send)?,
            labels: None,
            offers: Vec::new(),
        })
    }

    pub(super) fn available(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            !self.menu.closed()
        }
        #[cfg(not(target_os = "linux"))]
        {
            true
        }
    }

    fn update_menu(&mut self, lang: Locale, host: bool, status: Option<&Message>) {
        let labels = Some((lang, host, status.cloned()));
        if self.labels == labels {
            return;
        }
        self.labels = labels;
        let state = match status {
            Some(message) => message.render(lang),
            None => lang.text("未连接", "Offline").into(),
        };
        let title = format!("MouseAnywhere · {state}");
        self.menu.update(Labels {
            title,
            show: lang.text("显示窗口", "Show MouseAnywhere"),
            stop: if host {
                lang.text("停止共享", "Stop sharing")
            } else {
                lang.text("断开连接", "Disconnect")
            },
            running: status.is_some(),
            quit: lang.text("退出 MouseAnywhere", "Quit MouseAnywhere"),
        });
    }
}

impl App {
    // Return true for new requests that need a window even while in the tray.
    pub(super) fn refresh_tray(&mut self, running: bool, view: &View, hidden: bool) -> bool {
        let Some(tray) = &mut self.tray else {
            return false;
        };
        tray.update_menu(
            self.locale,
            self.prefs.host,
            running.then_some(&view.status),
        );
        // Wake once per new request, even when a different peer already has an offer open.
        let offers: Vec<_> = view
            .peers
            .iter()
            .filter(|p| p.progress.offer.is_some())
            .map(|p| p.id)
            .collect();
        let new_file = offers.iter().any(|id| !tray.offers.contains(id));
        tray.offers = offers;
        if hidden && running {
            let new_pair = self
                .hub
                .prompt()
                .is_some_and(|p| Some(p.deadline) != self.last_prompt);
            if new_file || new_pair {
                if new_file {
                    self.navigate(Page::Home);
                }
                return true;
            }
        }
        false
    }
}

const ICON_SIZE: u32 = 32;

// Match the app icon's 104-unit tile, without the outer shadow at tray sizes.
fn icon_pixels(template: bool) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((ICON_SIZE * ICON_SIZE * 4) as usize);
    let coord =
        |p: u32, sub: u32| (p as f32 + (sub as f32 + 0.5) / 4.) * 104. / ICON_SIZE as f32 - 52.;
    for y in 0..ICON_SIZE {
        for x in 0..ICON_SIZE {
            let mut coverage = 0;
            let mut hits = 0;
            for sample in 0..16 {
                let sx = coord(x, sample % 4);
                let sy = coord(y, sample / 4);
                let dx = (sx.abs() - 26.).max(0.);
                let dy = (sy.abs() - 26.).max(0.);
                if dx * dx + dy * dy > 26. * 26. {
                    continue;
                }
                coverage += 1;
                let px = sx / 3. + 9.;
                let py = sy / 3. + 10.;
                let mut inside = false;
                let mut prev = *CURSOR_POINTS.last().unwrap();
                for (a, b) in CURSOR_POINTS {
                    if (b > py) != (prev.1 > py) && px < a + (py - b) * (prev.0 - a) / (prev.1 - b)
                    {
                        inside = !inside;
                    }
                    prev = (a, b);
                }
                hits += u16::from(inside);
            }
            let alpha = |samples: u16| ((samples * 255 + 8) / 16) as u8;
            let rgba = if template {
                // AppKit tints the opaque tile. Cut the pointer out of its alpha mask.
                [0, 0, 0, alpha(coverage - hits)]
            } else {
                let [r, g, b, _] = LIME.lerp_to_gamma(INK, hits as f32 / 16.).to_array();
                [r, g, b, alpha(coverage)]
            };
            pixels.extend_from_slice(&rgba);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_logo_has_transparent_corners_and_a_dark_pointer_on_lime() {
        let pixels = icon_pixels(false);
        let size = ICON_SIZE as usize;
        let pixel = |x: usize, y: usize| {
            let offset = 4 * (y * size + x);
            &pixels[offset..offset + 4]
        };
        for x in [0, size - 1] {
            for y in [0, size - 1] {
                assert_eq!(pixel(x, y)[3], 0);
            }
        }
        assert_eq!(pixel(size / 2, 1), LIME.to_array());
        assert_eq!(pixel(size / 2, size / 2), INK.to_array());
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| (1..255).contains(&p[3])));
    }

    #[test]
    fn mac_template_has_a_transparent_pointer_in_a_rounded_tile() {
        let pixels = icon_pixels(true);
        let (rgba, _) = pixels.as_chunks::<4>();
        let size = ICON_SIZE as usize;
        let alpha = |x: usize, y: usize| rgba[y * size + x][3];
        assert!(rgba.iter().all(|p| p[..3] == [0, 0, 0]));
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(size / 2, 1), 255);
        assert_eq!(alpha(size / 2, size / 2), 0);
        assert!(rgba
            .chunks(size)
            .nth(size / 2)
            .unwrap()
            .iter()
            .any(|p| (1..255).contains(&p[3])));
    }
}
