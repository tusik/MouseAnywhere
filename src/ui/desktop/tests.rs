// Exercise a real tray service and native windows without touching the user's bus.
use super::*;
use async_io::block_on;
use winit::platform::{
    pump_events::{EventLoopExtPumpEvents, PumpStatus},
    wayland::{EventLoopBuilderExtWayland, EventLoopExtWayland},
};

struct Watcher(crossbeam_channel::Sender<String>);

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, service: &str) {
        self.0.send(service.to_owned()).unwrap();
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }
}

fn pump_until(
    events: &mut EventLoop<Event>,
    desktop: &mut Desktop,
    ready: impl Fn(&Desktop) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready(desktop) {
        assert!(Instant::now() < deadline, "desktop event timed out");
        assert!(
            matches!(
                events.pump_app_events(Some(Duration::from_millis(50)), desktop),
                PumpStatus::Continue
            ),
            "{:?}",
            desktop.error
        );
    }
}

#[test]
#[ignore = "requires dbus-run-session, a private config directory and Xvfb or Weston"]
fn private_bus_tray_lifecycle() -> Result<()> {
    assert_eq!(
        std::env::var("MOUSEANYWHERE_PRIVATE_TEST_BUS").as_deref(),
        Ok("1")
    );
    assert!(std::env::var_os("XDG_CONFIG_HOME").is_some());
    let (tx, rx) = crossbeam_channel::unbounded();
    let bus = block_on(
        zbus::connection::Builder::session()?
            .name("org.kde.StatusNotifierWatcher")?
            .serve_at("/StatusNotifierWatcher", Watcher(tx))?
            .build(),
    )?;
    let mut events = EventLoop::<Event>::with_user_event()
        .with_any_thread(true)
        .build()?;
    assert_eq!(events.is_wayland(), crate::platform::is_wayland());
    let mut desktop = Desktop::new(
        &events,
        ViewportBuilder::default().with_inner_size([958., 406.]),
        true,
    );
    desktop.app.prefs.close_to_tray = false;
    pump_until(&mut events, &mut desktop, |d| d.initial_login.is_none());
    assert!(desktop.window.is_none());
    let service = rx.recv_timeout(Duration::from_secs(3))?;
    let menu = block_on(zbus::Proxy::new(
        &bus,
        service.as_str(),
        "/MenuBar",
        "com.canonical.dbusmenu",
    ))?;
    let click = |id: i32| {
        block_on(menu.call_method(
            "Event",
            &(id, "clicked", zbus::zvariant::Value::from(0_i32), 0_u32),
        ))
        .unwrap();
    };
    let painted = |d: &Desktop| {
        d.window
            .as_ref()
            .is_some_and(|w| w.gui.egui_ctx.cumulative_pass_nr() > 0)
    };
    click(2); // First Show after login creates the window.
    pump_until(&mut events, &mut desktop, painted);
    let device = desktop.app.prefs.device;
    assert!(!desktop.close_to_tray());
    desktop.app.prefs.close_to_tray = true;
    for from_icon in [true, false] {
        assert!(desktop.close_to_tray());
        assert!(desktop.window.is_none());
        desktop.app.error = crate::i18n::Message::SettingsUnavailable;
        click(3); // Stop
        pump_until(&mut events, &mut desktop, |d| {
            matches!(d.app.error, crate::i18n::Message::Empty)
        });
        assert!(desktop.window.is_none());
        if from_icon {
            let icon = block_on(zbus::Proxy::new(
                &bus,
                service.as_str(),
                "/StatusNotifierItem",
                "org.kde.StatusNotifierItem",
            ))?;
            block_on(icon.call_method("Activate", &(0_i32, 0_i32)))?;
        } else {
            click(2); // Show
        }
        pump_until(&mut events, &mut desktop, painted);
        assert_eq!(desktop.app.prefs.device, device);
    }
    assert!(desktop.close_to_tray());
    click(5); // Quit
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "tray quit timed out");
        assert!(desktop.window.is_none());
        if let PumpStatus::Exit(code) =
            events.pump_app_events(Some(Duration::from_millis(100)), &mut desktop)
        {
            assert_eq!(code, 0);
            assert!(desktop.error.is_none());
            break;
        }
    }
    Ok(())
}
