//! Keep the desktop event loop and session alive independently of the window.
//! Wayland cannot hide or unminimize a toplevel through winit.
use super::{
    setup,
    tray::{Action, Tray},
    App,
};
use eframe::egui::{Context, ViewportBuilder};
use egui_glow::{
    egui_winit::{self, winit},
    EguiGlow,
};
use glutin::{
    config::ConfigTemplateBuilder,
    context::{ContextApi, ContextAttributesBuilder, PossiblyCurrentContext},
    display::GetGlDisplay,
    prelude::*,
    surface::{Surface, WindowSurface},
};
use glutin_winit::{DisplayBuilder, GlWindow};
use std::{
    error::Error,
    ffi::CString,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    platform::{
        startup_notify::WindowAttributesExtStartupNotify, wayland::ActiveEventLoopExtWayland,
    },
    raw_window_handle::HasWindowHandle,
    window::{ActivationToken, Window, WindowId},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Clone)]
enum Event {
    Tray(Action, Option<ActivationToken>),
    Repaint(Instant),
}

pub(crate) fn run(viewport: ViewportBuilder) -> Result<()> {
    let events = EventLoop::<Event>::with_user_event().build()?;
    let mut desktop = Desktop::new(&events, viewport);
    events.run_app(&mut desktop)?;
    desktop.error.map_or(Ok(()), Err)
}

struct Desktop {
    app: App,
    viewport: ViewportBuilder,
    proxy: EventLoopProxy<Event>,
    window: Option<MainWindow>,
    next_frame: Option<Instant>,
    next_check: Instant,
    error: Option<Box<dyn Error>>,
}

impl Desktop {
    fn new(events: &EventLoop<Event>, viewport: ViewportBuilder) -> Self {
        let proxy = events.create_proxy();
        let tray = Tray::new(move |action| {
            let token = ksni::current_xdg_activation_token().map(ActivationToken::from_raw);
            let _ = proxy.send_event(Event::Tray(action, token));
        });
        Self {
            app: App::with_tray(tray),
            viewport: viewport.with_app_id("MouseAnywhere"),
            proxy: events.create_proxy(),
            window: None,
            next_frame: None,
            next_check: Instant::now(),
            error: None,
        }
    }

    fn show(&mut self, events: &ActiveEventLoop, token: Option<ActivationToken>) {
        if let Some(main) = &self.window {
            if !events.is_wayland() {
                main.window.set_minimized(false);
                main.window.focus_window();
                return;
            }
            if main.window.has_focus() {
                return;
            }
            // A minimized Wayland window cannot be activated by focus_window().
            self.hide();
        }
        match MainWindow::open(events, &self.viewport, self.proxy.clone(), token) {
            Ok(window) => {
                window.window.request_redraw();
                self.window = Some(window);
            }
            Err(err) => {
                self.error = Some(err);
                events.exit();
            }
        }
    }

    fn close_to_tray(&mut self) -> bool {
        if !self.app.prefs.close_to_tray || !self.app.tray.as_ref().is_some_and(Tray::available) {
            return false;
        }
        self.hide();
        true
    }

    fn hide(&mut self) {
        if let Some(main) = self.window.take() {
            let size = main
                .window
                .inner_size()
                .to_logical::<f32>(main.window.scale_factor());
            self.viewport.inner_size = Some([size.width, size.height].into());
        }
        self.next_frame = None;
        self.app.show_key = false;
        self.app.save_settings();
    }

    fn check_background(&mut self, events: &ActiveEventLoop) {
        if self.app.tray.as_ref().is_some_and(|tray| !tray.available()) {
            self.app.tray = None;
            if self.window.is_none() {
                self.show(events, None);
            }
        } else if self.window.is_none() {
            let (running, view) = self.app.refresh_session();
            self.app.save_settings();
            if self.app.refresh_tray(running, &view, true) {
                self.show(events, None);
            }
        }
    }
}

impl ApplicationHandler<Event> for Desktop {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        self.show(events, None);
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        match event {
            Event::Tray(Action::Quit, _) => events.exit(),
            Event::Tray(Action::Show, token) => self.show(events, token),
            Event::Tray(Action::Stop, _) => {
                self.app.stop();
                self.next_check = Instant::now();
                self.next_frame = Some(Instant::now());
            }
            Event::Repaint(at) => {
                self.next_frame = Some(self.next_frame.map_or(at, |old| old.min(at)));
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(main) = self.window.as_mut().filter(|main| main.window.id() == id) else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => {
                if !self.close_to_tray() {
                    events.exit();
                }
            }
            WindowEvent::Destroyed => events.exit(),
            WindowEvent::RedrawRequested => {
                self.next_frame = None;
                main.gui.run(&main.window, |ctx| self.app.render(ctx));
                main.gui.paint(&main.window);
                main.window.pre_present_notify();
                if let Err(err) = main.surface.swap_buffers(&main.context) {
                    self.error = Some(err.into());
                    events.exit();
                }
            }
            _ => {
                if matches!(event, WindowEvent::Resized(_)) {
                    main.window.resize_surface(&main.surface, &main.context);
                }
                if main.gui.on_window_event(&main.window, &event).repaint {
                    main.window.request_redraw();
                }
            }
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.window = None;
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if events.exiting() {
            return;
        }
        let now = Instant::now();
        if self.next_check <= now {
            self.next_check = now + Duration::from_millis(500);
            self.check_background(events);
        }
        if self.next_frame.is_some_and(|at| at <= now) {
            self.next_frame = None;
            if let Some(main) = &self.window {
                main.window.request_redraw();
            }
        }
        events.set_control_flow(ControlFlow::WaitUntil(
            self.next_frame
                .map_or(self.next_check, |at| at.min(self.next_check)),
        ));
    }
}

// Drop GL resources before dropping their native window.
struct MainWindow {
    gui: EguiGlow,
    context: PossiblyCurrentContext,
    surface: Surface<WindowSurface>,
    window: Window,
}

impl MainWindow {
    fn open(
        events: &ActiveEventLoop,
        viewport: &ViewportBuilder,
        proxy: EventLoopProxy<Event>,
        token: Option<ActivationToken>,
    ) -> Result<Self> {
        let mut attrs = egui_winit::create_winit_window_attributes(
            &Context::default(),
            events,
            viewport.clone(),
        );
        if let Some(token) = token {
            attrs = attrs.with_activation_token(token);
        }
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(
                events,
                ConfigTemplateBuilder::new()
                    .with_depth_size(0)
                    .with_stencil_size(0),
                |mut configs| configs.next().expect("No compatible GL configuration"),
            )?;
        let window = window.ok_or("Missing desktop window")?;
        let display = config.display();
        let handle = Some(window.window_handle()?.as_raw());
        let attrs = window.build_surface_attributes(Default::default())?;
        // The window owns both handles and outlives the surface and context.
        let surface = unsafe { display.create_window_surface(&config, &attrs)? };
        let context = unsafe {
            display
                .create_context(&config, &ContextAttributesBuilder::new().build(handle))
                .or_else(|_| {
                    display.create_context(
                        &config,
                        &ContextAttributesBuilder::new()
                            .with_context_api(ContextApi::Gles(None))
                            .build(handle),
                    )
                })?
        }
        .make_current(&surface)?;
        // This thread owns the current GL context throughout rendering.
        let gl = unsafe {
            egui_glow::glow::Context::from_loader_function(|name| {
                display.get_proc_address(&CString::new(name).unwrap())
            })
        };
        let gui = EguiGlow::new(
            events,
            gl.into(),
            None,
            Some(window.scale_factor() as f32),
            true,
        );
        setup(&gui.egui_ctx);
        gui.egui_ctx.set_request_repaint_callback(move |info| {
            if let Some(at) = Instant::now().checked_add(info.delay) {
                let _ = proxy.send_event(Event::Repaint(at));
            }
        });
        Ok(Self {
            gui,
            context,
            surface,
            window,
        })
    }
}

impl Drop for MainWindow {
    fn drop(&mut self) {
        self.gui.destroy();
        let _ = self.context.make_not_current_in_place();
    }
}

#[cfg(test)]
mod tests;
