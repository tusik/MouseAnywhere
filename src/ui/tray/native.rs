use super::{icon_pixels, Action, Labels, ICON_SIZE};
use std::sync::Arc;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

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
