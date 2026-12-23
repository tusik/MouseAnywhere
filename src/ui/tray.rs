use super::{App, Context, Locale, Message, Page, View, ViewportCommand, CURSOR_POINTS, INK, LIME};
use crossbeam_channel::Receiver;
use std::sync::Arc;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

#[derive(Clone, Copy)]
enum Action {
    Show,
    Stop,
    Quit,
}

pub(super) struct Tray {
    icon: TrayIcon,
    status: MenuItem,
    show: MenuItem,
    stop: MenuItem,
    quit: MenuItem,
    labels: Option<(Locale, bool, Option<Message>)>,
    actions: Receiver<Action>,
    hidden: bool,
    offers: Vec<crate::wire::Id>,
}

impl Tray {
    pub(super) fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        #[cfg(windows)]
        let window = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let RawWindowHandle::Win32(handle) = cc.window_handle()?.as_raw() else {
                return Err("Expected a Win32 main window".into());
            };
            handle
        };
        let status = MenuItem::new("MouseAnywhere", false, None);
        let show = MenuItem::with_id("show", "Show MouseAnywhere", true, None);
        let stop = MenuItem::with_id("stop", "Stop sharing", false, None);
        let quit = MenuItem::with_id("quit", "Quit MouseAnywhere", true, None);
        let menu = Menu::with_items(&[
            &status,
            &show,
            &stop,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        let builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .with_tooltip("MouseAnywhere");
        let icon = Icon::from_rgba(icon_pixels(cfg!(target_os = "macos")), ICON_SIZE, ICON_SIZE)?;
        #[cfg(target_os = "macos")]
        let icon = builder.with_icon_templated(icon).build()?;
        #[cfg(windows)]
        let icon = builder.with_icon(icon).build()?;

        let (tx, actions) = crossbeam_channel::unbounded();
        let ctx = cc.egui_ctx.clone();
        let send = move |action| {
            if tx.send(action).is_ok() {
                #[cfg(windows)]
                wake_window(window, action);
                ctx.request_repaint();
            }
        };
        let menu_send = send.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event| match event.id.as_ref() {
            "show" => menu_send(Action::Show),
            "stop" => menu_send(Action::Stop),
            "quit" => menu_send(Action::Quit),
            _ => {}
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if cfg!(windows)
                && matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                )
            {
                send(Action::Show);
            }
        }));
        Ok(Self {
            icon,
            status,
            show,
            stop,
            quit,
            actions,
            labels: None,
            hidden: false,
            offers: Vec::new(),
        })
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
        self.status.set_text(&title);
        let _ = self.icon.set_tooltip(Some(title));
        self.show
            .set_text(lang.text("显示窗口", "Show MouseAnywhere"));
        self.stop.set_text(if host {
            lang.text("停止共享", "Stop sharing")
        } else {
            lang.text("断开连接", "Disconnect")
        });
        self.stop.set_enabled(status.is_some());
        self.quit
            .set_text(lang.text("退出 MouseAnywhere", "Quit MouseAnywhere"));
    }

    fn restore(&mut self, ctx: &Context) {
        self.hidden = false;
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }
}

#[cfg(windows)]
fn wake_window(window: raw_window_handle::Win32WindowHandle, action: Action) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, PostMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW, WM_CLOSE,
        WM_PAINT,
    };

    let hwnd = window.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    // tray-icon dispatches on the same thread that created the main window.
    unsafe {
        match action {
            Action::Show => {
                // SW_RESTORE would also unmaximize a hidden maximized window.
                let command = if IsIconic(hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                };
                ShowWindow(hwnd, command);
                SetForegroundWindow(hwnd);
            }
            Action::Quit | Action::Stop => {
                // A hidden window can miss winit's normal redraw. Queue the close
                // before the frame so eframe sees it in the same update as Quit.
                // Post asynchronously so the menu callback returns before tray teardown.
                if matches!(action, Action::Quit) {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                PostMessageW(hwnd, WM_PAINT, 0, 0);
            }
        }
    }
}

impl App {
    pub(super) fn handle_tray(&mut self, ctx: &Context) {
        while let Some(tray) = &mut self.tray {
            let Ok(action) = tray.actions.try_recv() else {
                break;
            };
            match action {
                Action::Show => tray.restore(ctx),
                Action::Stop => self.stop(),
                Action::Quit => {
                    // Let eframe close normally and App::drop stop the workers and save settings.
                    self.tray = None;
                    if !ctx.input(|i| i.viewport().close_requested()) {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    return;
                }
            }
        }
    }

    pub(super) fn background(&mut self, ctx: &Context, running: bool, view: &View) -> bool {
        let Some(tray) = &mut self.tray else {
            return false;
        };
        tray.update_menu(
            self.locale,
            self.prefs.host,
            running.then_some(&view.status),
        );
        if hide_on_close(ctx, self.prefs.close_to_tray) {
            self.show_key = false;
            tray.hidden = true;
        }

        // Wake once per new request, even when a different peer already has an offer open.
        let offers: Vec<_> = view
            .peers
            .iter()
            .filter(|p| p.progress.offer.is_some())
            .map(|p| p.id)
            .collect();
        let new_file = offers.iter().any(|id| !tray.offers.contains(id));
        tray.offers = offers;
        if tray.hidden && running {
            let new_pair = self
                .hub
                .prompt()
                .is_some_and(|p| Some(p.deadline) != self.last_prompt);
            if new_file || new_pair {
                tray.restore(ctx);
                if new_file {
                    self.navigate(Page::Home);
                }
                return false;
            }
        }
        tray.hidden
    }
}

fn hide_on_close(ctx: &Context, enabled: bool) -> bool {
    if !enabled || !ctx.input(|i| i.viewport().close_requested()) {
        return false;
    }
    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
    ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    true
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
    use eframe::egui::{RawInput, ViewportEvent, ViewportId};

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

    #[test]
    fn only_cancel_close_when_background_mode_is_enabled() {
        for enabled in [true, false] {
            let mut input = RawInput::default();
            input
                .viewports
                .get_mut(&ViewportId::ROOT)
                .unwrap()
                .events
                .push(ViewportEvent::Close);
            let output = Context::default().run(input, |ctx| {
                assert_eq!(hide_on_close(ctx, enabled), enabled);
            });
            let commands = &output.viewport_output[&ViewportId::ROOT].commands;
            assert_eq!(commands.contains(&ViewportCommand::CancelClose), enabled);
            assert_eq!(commands.contains(&ViewportCommand::Visible(false)), enabled);
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use raw_window_handle::Win32WindowHandle;
    use std::{num::NonZeroIsize, ptr::null_mut};
    use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

    fn with_hidden_window(test: impl FnOnce(HWND, Win32WindowHandle)) {
        // Use a built-in window class without starting an event loop.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                windows_sys::w!("STATIC"),
                std::ptr::null(),
                WS_POPUP,
                -100,
                -100,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            let window = Win32WindowHandle::new(NonZeroIsize::new(hwnd as isize).unwrap());
            assert_eq!(IsWindowVisible(hwnd), 0);
            test(hwnd, window);
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn restores_hidden_and_minimized_windows_without_a_paint_event() {
        with_hidden_window(|hwnd, window| unsafe {
            wake_window(window, Action::Show);
            assert_ne!(IsWindowVisible(hwnd), 0);

            ShowWindow(hwnd, SW_MINIMIZE);
            assert_ne!(IsIconic(hwnd), 0);
            wake_window(window, Action::Show);
            assert_eq!(IsIconic(hwnd), 0);
            assert_ne!(IsWindowVisible(hwnd), 0);
        });
    }

    #[test]
    fn quit_queues_close_before_the_frame_without_showing_the_window() {
        with_hidden_window(|hwnd, window| unsafe {
            let mut msg: MSG = std::mem::zeroed();
            let mut next_message = || {
                assert_ne!(
                    PeekMessageW(&mut msg, hwnd, WM_PAINT, WM_CLOSE, PM_REMOVE),
                    0
                );
                msg.message
            };
            wake_window(window, Action::Stop);
            assert_eq!(next_message(), WM_PAINT);
            wake_window(window, Action::Quit);
            assert_eq!(next_message(), WM_CLOSE);
            assert_eq!(next_message(), WM_PAINT);
            assert_eq!(IsWindowVisible(hwnd), 0);
        });
    }
}
