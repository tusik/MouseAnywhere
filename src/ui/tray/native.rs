use super::{icon_pixels, Action, Labels, ICON_SIZE};
use std::sync::Arc;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

#[cfg(windows)]
pub(super) fn wake_window(window: raw_window_handle::Win32WindowHandle, action: Action) {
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

pub(super) struct MenuHandle {
    icon: TrayIcon,
    status: MenuItem,
    show: MenuItem,
    stop: MenuItem,
    quit: MenuItem,
}
impl MenuHandle {
    pub fn new(
        send: impl Fn(Action) + Send + Sync + Clone + 'static,
    ) -> Result<Self, Box<dyn std::error::Error>> {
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
        })
    }
    pub fn update(&self, labels: Labels) {
        self.status.set_text(&labels.title);
        let _ = self.icon.set_tooltip(Some(labels.title));
        self.show.set_text(labels.show);
        self.stop.set_text(labels.stop);
        self.stop.set_enabled(labels.running);
        self.quit.set_text(labels.quit);
    }
}

#[cfg(all(test, windows))]
mod tests {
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
