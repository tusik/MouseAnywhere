use crate::{
    discovery::Discovery,
    i18n::{Language, Locale, Message},
    keystore::{KeyStore, Slot},
    router::{Cell, Direction, EdgeRange, EdgeRules, ScreenEdge, LOCAL},
    session::{Command, Config, DeviceView, Session, View, PORT},
    settings::{self, Credential, Preferences, SharedPositions},
    transfer::readable_size,
    wire::{
        pairing::{Hub, Method},
        DeviceId, Id,
    },
};
use eframe::egui::*;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::{Duration, Instant},
};

pub(crate) mod desktop;
mod pairing;
#[cfg(target_os = "macos")]
mod permissions;
mod theme;
mod tray;
use theme::*;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Page {
    Home,
    General,
    Devices,
    Screens,
    Switching,
    Clipboard,
}

impl Page {
    fn settings(host: bool) -> &'static [Self] {
        if host {
            &[
                Self::General,
                Self::Devices,
                Self::Screens,
                Self::Switching,
                Self::Clipboard,
            ]
        } else {
            &[Self::General, Self::Devices, Self::Clipboard]
        }
    }

    fn label(self, lang: Locale) -> &'static str {
        match self {
            Self::Home => lang.text("返回主页", "Back to home"),
            Self::Devices => lang.text("设备管理", "Devices"),
            Self::General => lang.text("通用", "General"),
            Self::Screens => lang.text("屏幕排列", "Screen layout"),
            Self::Switching => lang.text("切换与快捷键", "Switching"),
            Self::Clipboard => lang.text("剪贴板", "Clipboard"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ManualMode {
    Key,
    Request,
}

pub struct App {
    tray: Option<tray::Tray>,
    prefs: Preferences,
    autostart: bool,
    autostart_error: Option<String>,
    locale: Locale,
    saved: Option<Preferences>,
    positions: SharedPositions,
    path: Option<std::path::PathBuf>,
    last_save: Instant,
    save_error: Option<Message>,
    addresses: Vec<String>,
    key: Credential,
    code: Credential,
    hub: Hub,
    discovery: Option<mdns_sd::Result<Discovery>>,
    manual: Option<ManualMode>,
    removing: Option<DeviceId>,
    last_prompt: Option<Instant>,
    pair_storage_error: bool,
    show_key: bool,
    page: Page,
    show_edges: bool,
    session: Option<Session>,
    error: Message,
    copied: Option<Instant>,
    #[cfg(target_os = "macos")]
    access: Option<crate::platform::AccessReport>,
}

fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let windows = std::env::var("WINDIR").unwrap_or_else(|_| "C:/Windows".into());
    for path in [
        format!("{windows}/Fonts/msyh.ttc"),
        format!("{windows}/Fonts/simhei.ttf"),
        "/System/Library/Fonts/PingFang.ttc".into(),
        "/System/Library/Fonts/STHeiti Light.ttc".into(),
        #[cfg(target_os = "linux")]
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
        #[cfg(target_os = "linux")]
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into(),
        #[cfg(target_os = "linux")]
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc".into(),
        #[cfg(target_os = "linux")]
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc".into(),
    ] {
        if let Ok(data) = std::fs::read(path) {
            fonts
                .font_data
                .insert("cjk".into(), FontData::from_owned(data).into());
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts.families.get_mut(&family).unwrap().push("cjk".into());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
    theme::apply(ctx);
}

fn text(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).size(size).color(color)
}
fn note(ui: &mut Ui, s: impl Into<String>) {
    ui.label(text(s, 13., MUTED));
}
fn title(ui: &mut Ui, s: &str) {
    ui.label(text(s, 18., INK).strong());
}
fn inline_action(ui: &mut Ui, label: &str) -> Response {
    ui.link(text(label, 14., ACCENT))
}

fn field_label(ui: &mut Ui, label: &str, width: f32) {
    ui.allocate_ui_with_layout(
        vec2(width, 30.),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.label(text(label, 15., MUTED));
        },
    );
}

fn primary_action(ui: &mut Ui, label: &str) -> bool {
    action_button(ui, label, [ui.available_width(), 40.])
}

fn action_button(ui: &mut Ui, label: &str, size: [f32; 2]) -> bool {
    let background = ui.painter().add(Shape::Noop);
    let response = ui.add_sized(
        size,
        Button::new(text(label, 15., Color32::WHITE).strong()).frame(false),
    );
    let fill = if response.is_pointer_button_down_on() {
        ACTION_PRESSED
    } else if response.hovered() {
        ACTION_HOVER
    } else {
        ACTION
    };
    ui.painter()
        .set(background, Shape::rect_filled(response.rect, 5, fill));
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.),
            7,
            Stroke::new(1.5f32, FOCUS),
            StrokeKind::Outside,
        );
    }
    response.clicked()
}

fn tab(ui: &mut Ui, width: f32, label: &str, selected: bool) -> bool {
    let color = if selected { INK } else { MUTED };
    let response = ui.add_sized(
        [width, 34.],
        Button::new(text(label, 15., color)).frame(false),
    );
    let line = if selected {
        Stroke::new(2.0f32, FOCUS)
    } else if response.hovered() || response.has_focus() {
        Stroke::new(1.0f32, ACCENT)
    } else {
        Stroke::new(1.0f32, LINE)
    };
    ui.painter()
        .hline(response.rect.x_range(), response.rect.bottom(), line);
    response.clicked()
}

fn divider(ui: &mut Ui) {
    ui.add(Separator::default().horizontal().spacing(10.));
}

fn toggle(ui: &mut Ui, checked: &mut bool, label: &str, detail: &str) -> bool {
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::click());
    if response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *checked, label)
    });
    let t = ui
        .ctx()
        .animate_bool(ui.make_persistent_id(label), *checked);
    let p = ui.painter();
    let r = Rect::from_center_size(pos2(rect.right() - 18., rect.center().y), vec2(36., 20.));
    p.rect_filled(r, 10, TRACK.lerp_to_gamma(ACTION, t));
    if response.hovered() || response.has_focus() {
        p.rect_stroke(
            r.expand(2.),
            12,
            Stroke::new(1.0f32, ACCENT),
            StrokeKind::Outside,
        );
    }
    p.circle_filled(
        pos2(r.left() + 10. + 16. * t, r.center().y),
        7.,
        PANEL.lerp_to_gamma(LIME, t),
    );
    p.text(
        rect.left_top(),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(15.),
        INK,
    );
    p.text(
        rect.left_bottom() - vec2(0., 4.),
        Align2::LEFT_BOTTOM,
        detail,
        FontId::proportional(13.),
        MUTED,
    );
    response.clicked()
}
const CURSOR_POINTS: [(f32, f32); 7] = [
    (0., 0.),
    (4., 19.),
    (8., 13.),
    (14., 20.),
    (17., 17.),
    (11., 10.),
    (18., 8.),
];
fn cursor(p: &Painter, at: Pos2, scale: f32, color: Color32) {
    let points = CURSOR_POINTS.map(|(x, y)| at + vec2(x, y) * scale);
    for tri in [[0, 1, 2], [0, 2, 5], [0, 5, 6], [2, 3, 4], [2, 4, 5]] {
        p.add(Shape::convex_polygon(
            tri.map(|i| points[i]).to_vec(),
            color,
            Stroke::NONE,
        ));
    }
}

fn mark_edge(p: &Painter, rect: Rect, dir: Direction, range: EdgeRange) {
    let (a, b) = match dir {
        Direction::Left => (rect.left_top(), rect.left_bottom()),
        Direction::Right => (rect.right_top(), rect.right_bottom()),
        Direction::Up => (rect.left_top(), rect.right_top()),
        Direction::Down => (rect.left_bottom(), rect.right_bottom()),
    };
    let point = |percent: u8| a + (b - a) * (f32::from(percent) / 100.);
    p.line_segment(
        [point(range.start), point(range.end)],
        Stroke::new(4.0f32, EDGE),
    );
}

fn side_name(lang: Locale, side: Direction) -> &'static str {
    match side {
        Direction::Left => lang.text("左边", "Left"),
        Direction::Right => lang.text("右边", "Right"),
        Direction::Up => lang.text("上边", "Top"),
        Direction::Down => lang.text("下边", "Bottom"),
    }
}

// Fit by rendered width so Latin and CJK device names get the same space.
fn device_combo(ui: &Ui, key: &str, label: &str, width: f32) -> ComboBox {
    let spacing = ui.spacing();
    let available =
        width - 2. * spacing.button_padding.x - spacing.icon_spacing - spacing.icon_width;
    let text = WidgetText::from(label).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        available,
        TextStyle::Button,
    );
    ComboBox::from_id_salt(key).width(width).selected_text(text)
}

fn side_picker(lang: Locale, ui: &mut Ui, key: &str, side: &mut Direction) -> bool {
    let old = *side;
    ComboBox::from_id_salt(key)
        .width(74.)
        .selected_text(side_name(lang, old))
        .show_ui(ui, |ui| {
            for d in Direction::ALL {
                ui.selectable_value(side, d, side_name(lang, d));
            }
        });
    old != *side
}

// A temporary fallback while the preferred computer is offline must not
// replace the user's selection when devices connect in a different order.
fn device_picker<'a>(
    lang: Locale,
    ui: &mut Ui,
    key: &str,
    peers: &'a [DeviceView],
    preferred: &mut String,
    exclude: Id,
    width: f32,
) -> &'a DeviceView {
    let choices = peers.iter().filter(|p| p.id != exclude);
    let mut current = choices
        .clone()
        .find(|p| p.identity == *preferred)
        .or_else(|| choices.clone().next())
        .unwrap();
    let label = |p: &'a DeviceView| {
        if p.id == LOCAL {
            lang.text("本机", "Local")
        } else {
            p.name.as_str()
        }
    };
    device_combo(ui, key, label(current), width).show_ui(ui, |ui| {
        for peer in choices {
            if ui
                .selectable_label(current.id == peer.id, label(peer))
                .clicked()
            {
                preferred.clone_from(&peer.identity);
                current = peer;
            }
        }
    });
    current
}

impl App {
    fn new() -> Self {
        let loaded = settings::path().and_then(|path| {
            Preferences::load(&path)
                .map(|prefs| (path, prefs))
                .map_err(|e| Message::SettingsRead(e.to_string()))
        });
        let (path, mut prefs, save_error) = match loaded {
            Ok((path, prefs)) => (Some(path), prefs, None),
            Err(e) => (None, Preferences::default(), Some(e)),
        };
        let mut addresses: Vec<_> = local_ip_address::list_afinet_netifas()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, addr)| match addr {
                IpAddr::V4(v) if !v.is_loopback() && !v.is_unspecified() => Some(v),
                _ => None,
            })
            .collect();
        let default = local_ip_address::local_ip().ok();
        addresses.sort_by_key(|ip| (!ip.is_private(), Some(IpAddr::V4(*ip)) != default, *ip));
        addresses.dedup();
        let addresses: Vec<_> = addresses.into_iter().map(|ip| ip.to_string()).collect();
        if !addresses.contains(&prefs.ip) {
            prefs.ip = addresses.first().cloned().unwrap_or_default();
        }
        let store = KeyStore::new(path.as_deref());
        let registered = crate::autostart::enabled();
        // Missing or unreadable preferences must never start a default host.
        let restore = matches!(registered, Ok(true)) && path.as_ref().is_some_and(|p| p.is_file());
        let mut app = Self {
            autostart: matches!(registered, Ok(true)),
            autostart_error: registered.err().map(|e| e.to_string()),
            tray: None,
            path,
            save_error,
            positions: std::sync::Arc::new(std::sync::Mutex::new(prefs.positions.clone())),
            locale: prefs.language.resolve(),
            hub: Hub::load(&store, &prefs.pairs),
            discovery: None,
            manual: None,
            removing: None,
            last_prompt: None,
            pair_storage_error: false,
            prefs,
            saved: None,
            last_save: Instant::now(),
            addresses,
            key: Credential::load(&store, Slot::Host),
            code: Credential::load(&store, Slot::Receiver),
            show_key: false,
            page: Page::Home,
            show_edges: false,
            session: None,
            error: Message::Empty,
            copied: None,
            #[cfg(target_os = "macos")]
            access: None,
        };
        app.save_settings();
        if restore {
            app.error = app.restore_session().err().unwrap_or_default();
        }
        app
    }
    fn save_settings(&mut self) {
        self.last_save = Instant::now();
        self.pair_storage_error = self.prefs.sync_connections(&self.hub, &self.code);
        self.key.save();
        self.code.save();
        let Some(path) = &self.path else { return };
        {
            let positions = self.positions.lock().unwrap();
            if *positions != self.prefs.positions {
                self.prefs.positions.clone_from(&positions);
            }
        }
        if self.saved.as_ref() == Some(&self.prefs) {
            return;
        }
        match self.prefs.save(path) {
            Ok(()) => {
                self.saved = Some(self.prefs.clone());
                self.save_error = None;
            }
            Err(e) => self.save_error = Some(Message::SettingsWrite(e.to_string())),
        }
    }
    fn stop(&mut self) {
        self.session = None;
        self.save_settings();
        self.show_key = false;
        self.error = Message::Empty;
    }
    fn launch(&mut self, method: Method) {
        self.show_key = false;
        self.error = self.start(method, false).err().unwrap_or_default();
    }
    fn restore_session(&mut self) -> Result<(), Message> {
        let Some(method) = self.prefs.startup_method(&self.hub)? else {
            return Ok(());
        };
        if method == Method::Manual {
            let credential = if self.prefs.host {
                &self.key
            } else {
                self.manual = Some(ManualMode::Key);
                &self.code
            };
            if let Some(error) = &credential.error {
                return Err(error.clone());
            }
        }
        self.start(method, true)
    }

    fn start(&mut self, method: Method, startup: bool) -> Result<(), Message> {
        self.session = None;
        #[cfg(target_os = "macos")]
        {
            self.access = None;
        }
        let name = self.prefs.name.trim().to_owned();
        if !crate::wire::valid_name(&name) {
            return Err(Message::NameRequired);
        }
        let (host, key) = if self.prefs.host {
            (
                None,
                settings::parse_key(&self.key.value).ok_or(Message::InvalidKey)?,
            )
        } else {
            let addr = self
                .prefs
                .addr
                .trim()
                .parse::<Ipv4Addr>()
                .map_err(|_| Message::HostRequired)?;
            let key = match (method, settings::parse_key(&self.code.value)) {
                (Method::Manual, None) => return Err(Message::KeyRequired),
                (_, key) => key.unwrap_or_default(),
            };
            (Some(SocketAddr::new(IpAddr::V4(addr), PORT)), key)
        };
        self.save_settings();
        self.discovery = None;
        self.session = Some(Session::launch(Config {
            method,
            startup,
            hub: self.hub.clone(),
            edges: self.prefs.edges.clone(),
            device: self.prefs.device,
            positions: self.positions.clone(),
            name,
            key,
            host,
            options: self.prefs.options,
        }));
        Ok(())
    }
    fn send(&self, c: Command) {
        if let Some(s) = &self.session {
            s.command(c)
        }
    }
    fn navigate(&mut self, page: Page) {
        self.show_key = false;
        self.removing = None;
        #[cfg(target_os = "macos")]
        if page == Page::General {
            self.access = None;
        }
        self.page = page;
    }

    fn header(&mut self, ui: &mut Ui, view: &View, running: bool) {
        let lang = self.locale;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(38., 38.), Sense::hover());
            ui.painter().rect_filled(r, 10, LIME);
            cursor(ui.painter(), r.min + vec2(9., 8.), 1.1, INK);
            ui.label(text("MouseAnywhere", 23., INK).strong());
            ui.label(text(crate::version_label(), 13., MUTED).monospace());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (target, label) = if self.page == Page::Home {
                    (Page::General, lang.text("设置", "Settings"))
                } else if view.peers.iter().any(|p| p.progress.offer.is_some()) {
                    (
                        Page::Home,
                        lang.text("收到文件 · 返回主页", "File offer · Back"),
                    )
                } else {
                    (Page::Home, Page::Home.label(lang))
                };
                if ui.button(text(label, 15., INK)).clicked() {
                    self.navigate(target);
                }
                #[cfg(target_os = "macos")]
                if !running
                    && self.page == Page::Home
                    && self.access.as_ref().is_some_and(|report| !report.ready())
                    && inline_action(ui, lang.text("设置权限", "Set up permissions")).clicked()
                {
                    self.navigate(Page::General);
                }
                if self.prefs.host
                    && view.layout.active != LOCAL
                    && inline_action(ui, lang.text("回到本机  F10", "Return here  F10")).clicked()
                {
                    self.send(Command::Home);
                }
                ui.separator();
                if running {
                    ui.label(text(
                        format!("●  {}", view.status.render(self.locale)),
                        14.,
                        if view.peers.len() >= 2 {
                            SUCCESS
                        } else {
                            ACCENT
                        },
                    ));
                } else {
                    note(ui, self.locale.text("●  未连接", "●  Offline"));
                }
            });
        });
    }

    fn layout(&mut self, ui: &mut Ui, view: &View, running: bool) {
        let lang = self.locale;
        ui.vertical(|ui| {
            let editing = self.page == Page::Screens;
            let editable = running && self.prefs.host && view.peers.len() >= 2;
            let synced = !self.prefs.host && view.local_screen != LOCAL;
            ui.horizontal(|ui| {
                title(
                    ui,
                    if self.prefs.host || synced {
                        lang.text("屏幕排列", "Screen layout")
                    } else {
                        lang.text("连接示意", "Connection preview")
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !editing {
                        if synced {
                            note(ui, lang.text("与主控机同步", "Synced with host"));
                        } else if !self.prefs.host && view.peers.len() >= 2 {
                            note(ui, lang.text("未收到主控机的排列", "No layout from host"));
                        }
                        if self.prefs.host
                            && inline_action(ui, lang.text("调整排列", "Edit layout")).clicked()
                        {
                            self.navigate(Page::Screens);
                        }
                        return;
                    }
                    if editable
                        && inline_action(ui, lang.text("恢复横排", "Reset to row")).clicked()
                    {
                        self.send(Command::ResetLayout);
                    }
                    note(
                        ui,
                        if editable && !self.prefs.options.edge {
                            lang.text("屏幕边缘切换已关闭", "Edge switching is off")
                        } else if editable {
                            lang.text(
                                "绿色粗线表示鼠标可穿过的区域",
                                "Move across a highlighted edge to switch screens",
                            )
                        } else {
                            lang.text(
                                "连接后可为每条边指定目标电脑",
                                "Connect to choose where each screen edge leads",
                            )
                        },
                    );
                });
            });
            let demo = view.peers.len() < 2;
            let devices: Vec<_> = if demo {
                vec![
                    (LOCAL, self.prefs.name.as_str(), (0, 0)),
                    if self.prefs.host {
                        (
                            1,
                            lang.text("等待加入", "Waiting"),
                            self.prefs.options.default_side.adjacent((0, 0)),
                        )
                    } else {
                        (1, lang.text("主控机", "Host"), (-1, 0))
                    },
                ]
            } else {
                view.layout
                    .screens
                    .iter()
                    .map(|(id, name, cell)| (*id, name.as_str(), *cell))
                    .collect()
            };
            let (mut left, mut top) = devices[0].2;
            let (mut right, mut bottom) = devices[0].2;
            for &(_, _, (x, y)) in &devices {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x);
                bottom = bottom.max(y);
            }
            let cols = (right - left + 1) as f32;
            let rows = (bottom - top + 1) as f32;
            let width = ui.available_width();
            let pitch = vec2((width / cols).clamp(122., 230.), 94.);
            let mut selected = None;
            ScrollArea::both()
                .id_salt("displays")
                .max_height(if editing { 290. } else { 188. })
                .show(ui, |ui| {
                    let size = vec2(width.max(cols * pitch.x), (rows * pitch.y).max(106.));
                    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                    let center = |(x, y): Cell| {
                        r.center()
                            + vec2(
                                ((x - left) as f32 - (cols - 1.) * 0.5) * pitch.x,
                                ((y - top) as f32 - (rows - 1.) * 0.5) * pitch.y - 4.,
                            )
                    };
                    let p = ui.painter();
                    for &(id, _, cell) in &devices {
                        for dir in [Direction::Right, Direction::Down] {
                            let next = dir.adjacent(cell);
                            if devices.iter().any(|d| {
                                d.2 == next
                                    && (!(editable || synced)
                                        || view.layout.routes.contains(&(
                                            id,
                                            dir,
                                            d.0,
                                            dir.opposite(),
                                        )))
                            }) {
                                p.line_segment(
                                    [center(cell), center(next)],
                                    Stroke::new(1.5f32, CONNECTION),
                                );
                            }
                        }
                    }
                    for &(id, name, cell) in &devices {
                        let active = id == view.layout.active;
                        let at = center(cell);
                        let rect = Rect::from_center_size(at, vec2((pitch.x - 18.).min(142.), 68.));
                        let (color, fill) = if active {
                            (FOCUS, HIGHLIGHT)
                        } else {
                            (DISPLAY_BORDER, PANEL)
                        };
                        p.rect_filled(rect, 4, fill);
                        p.rect_stroke(rect, 4, Stroke::new(1.5f32, color), StrokeKind::Inside);
                        let foot = rect.center_bottom() + vec2(0., 6.);
                        p.line_segment([rect.center_bottom(), foot], Stroke::new(3.0f32, color));
                        p.line_segment(
                            [foot - vec2(14., 0.), foot + vec2(14., 0.)],
                            Stroke::new(3.0f32, color),
                        );
                        let subtitle = if id == view.local_screen {
                            lang.text("本机", "Local")
                        } else if demo {
                            lang.text("尚未连接", "Offline")
                        } else if self.prefs.host || (synced && id != LOCAL) {
                            lang.text("接收机", "Receiver")
                        } else {
                            lang.text("主控机", "Host")
                        };
                        let label = WidgetText::from(text(name, 14., INK)).into_galley(
                            ui,
                            Some(TextWrapMode::Truncate),
                            rect.width() - 16.,
                            TextStyle::Body,
                        );
                        let origin = at - vec2(0., 11.) - label.size() / 2.;
                        p.galley(origin, label, INK);
                        p.text(
                            at + vec2(0., 12.),
                            Align2::CENTER_CENTER,
                            subtitle,
                            FontId::proportional(12.),
                            if active { ACCENT } else { MUTED },
                        );
                        if active {
                            cursor(p, at + vec2(rect.width() * 0.32, 5.), 0.76, ACCENT);
                        }
                        if let Some(range) = view.layout.edge_range.filter(|_| editable || synced) {
                            for dir in Direction::ALL {
                                if view.layout.routes.iter().any(|r| r.0 == id && r.1 == dir) {
                                    mark_edge(p, rect, dir, range);
                                }
                            }
                        }
                        if editable
                            && id != LOCAL
                            && ui
                                .interact(rect, ui.id().with(("display", id)), Sense::click())
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text(match lang {
                                    Locale::Zh => format!("设置「{name}」的方位"),
                                    Locale::En => format!("Position {name}"),
                                })
                                .clicked()
                        {
                            selected = Some(id);
                        }
                    }
                });
            if let Some(peer) = view.peers.iter().find(|p| Some(p.id) == selected) {
                self.prefs.moving.clone_from(&peer.identity);
                self.navigate(Page::Screens);
            }
            if editing && editable {
                self.placement_controls(ui, view);
            }
            if editing {
                self.edge_controls(ui, view);
            }
            if let Some(name) = &view.unreachable {
                ui.colored_label(
                    RED,
                    match lang {
                        Locale::Zh => {
                            format!("鼠标无法从本机移到「{name}」。请检查穿屏边缘或调整屏幕排列。")
                        }
                        Locale::En => {
                            format!("Can’t reach {name}. Check the screen edges or layout.")
                        }
                    },
                );
            }
        });
    }

    fn edge_controls(&mut self, ui: &mut Ui, view: &View) {
        let lang = self.locale;
        ui.horizontal_wrapped(|ui| {
            ui.label(lang.text("新电脑默认在本机", "New screen position"));
            if side_picker(lang, ui, "new_side", &mut self.prefs.options.default_side) {
                self.send(Command::Update(self.prefs.options));
            }
            note(
                ui,
                lang.text(
                    "仅用于首次连接，已配对电脑沿用上次设置",
                    "Previously paired computers keep their positions",
                ),
            );
            if !self.prefs.device_names.is_empty() {
                let label = if self.show_edges {
                    lang.text("收起穿屏边缘", "Hide screen edges")
                } else if self.prefs.edges != EdgeRules::default() {
                    lang.text("编辑穿屏边缘", "Edit custom edges")
                } else {
                    lang.text("自定义穿屏边缘", "Customize screen edges")
                };
                if inline_action(ui, label).clicked() {
                    self.show_edges = !self.show_edges;
                }
            }
        });
        if !self.show_edges || self.prefs.device_names.is_empty() {
            return;
        }
        let mut names = vec![(String::new(), lang.text("本机", "Local").to_owned())];
        for (index, (key, name)) in self.prefs.device_names.iter().enumerate() {
            let online = view.peers.iter().any(|p| p.identity == *key);
            let mut label = name.clone();
            if self
                .prefs
                .device_names
                .values()
                .filter(|n| *n == name)
                .count()
                > 1
            {
                label = format!("{} · {label}", index + 1);
            }
            if !online {
                label = format!("{} · {label}", lang.text("离线", "Offline"));
            }
            names.push((key.clone(), label));
        }
        let label = |key: &str| {
            names
                .iter()
                .find(|(k, _)| k == key)
                .map_or(lang.text("未知电脑", "Unknown"), |(_, n)| n.as_str())
        };
        let previous = self.prefs.edges.clone();
        let rules = &mut self.prefs.edges;
        let source = &mut self.prefs.edge_source;
        ui.horizontal_wrapped(|ui| {
            ui.label(lang.text("从", "Exit from"));
            device_combo(ui, "edge_source", label(source), 145.).show_ui(ui, |ui| {
                for (key, name) in &names {
                    ui.selectable_value(source, key.clone(), name);
                }
            });
            if lang == Locale::Zh {
                ui.label("移出");
            }
            note(
                ui,
                lang.text(
                    "指定目标和进入边后可原路返回，优先于屏幕排列",
                    "Custom routes work both ways and override the layout",
                ),
            );
            if inline_action(ui, lang.text("全部按排列", "Reset all routes")).clicked() {
                *rules = EdgeRules::default();
            }
        });
        let source_id = view
            .peers
            .iter()
            .find(|p| p.identity == *source)
            .map(|p| p.id);
        ui.columns(2, |cols| {
            for (i, side) in Direction::ALL.into_iter().enumerate() {
                let edge = ScreenEdge {
                    device: source.clone(),
                    side,
                };
                let automatic = view
                    .layout
                    .routes
                    .iter()
                    .find(|r| Some(r.0) == source_id && r.1 == side)
                    .and_then(|r| view.peers.iter().find(|p| p.id == r.2))
                    .map(|p| ScreenEdge {
                        device: p.identity.clone(),
                        side: side.opposite(),
                    });
                let paired = rules.paired(source, side).cloned();
                let disabled = rules.disabled(source, side);
                let title = if let Some(target) = &paired {
                    label(&target.device).to_owned()
                } else if disabled {
                    lang.text("不切换", "Off").to_owned()
                } else if let Some(target) = &automatic {
                    format!("{} · {}", lang.text("自动", "Auto"), label(&target.device))
                } else {
                    lang.text("按排列", "Layout").to_owned()
                };
                cols[i % 2].push_id(side as u8, |ui| {
                    ui.horizontal(|ui| {
                        field_label(ui, side_name(lang, side), 52.);
                        device_combo(ui, "target_edge", &title, 152.)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        !disabled && paired.is_none(),
                                        lang.text("按排列", "Layout"),
                                    )
                                    .clicked()
                                {
                                    rules.clear(&edge);
                                }
                                if ui
                                    .selectable_label(disabled, lang.text("不切换", "Off"))
                                    .clicked()
                                {
                                    rules.disable(edge.clone());
                                }
                                for (key, name) in names.iter().filter(|(key, _)| key != source) {
                                    let selected =
                                        paired.as_ref().is_some_and(|p| p.device == *key);
                                    if ui.selectable_label(selected, name).clicked() && !selected {
                                        rules.pair(
                                            edge.clone(),
                                            ScreenEdge {
                                                device: key.clone(),
                                                side: side.opposite(),
                                            },
                                        );
                                    }
                                }
                            })
                            .response
                            .on_hover_text(title);
                        if let Some(mut target) = paired.or(automatic) {
                            ui.label(lang.text("从", "Enter"));
                            if side_picker(lang, ui, "incoming", &mut target.side) {
                                rules.pair(edge, target);
                            }
                            if lang == Locale::Zh {
                                ui.label("进入");
                            }
                        }
                    })
                });
            }
        });
        if self.prefs.edges != previous {
            self.send(Command::Edges(self.prefs.edges.clone()));
        }
    }

    fn placement_controls(&mut self, ui: &mut Ui, view: &View) {
        let lang = self.locale;
        let peers = &view.peers;
        ui.horizontal_wrapped(|ui| {
            ui.label(lang.text("将", "Place"));
            let moving = device_picker(
                lang,
                ui,
                "moving",
                peers,
                &mut self.prefs.moving,
                LOCAL,
                146.,
            );
            ui.label(lang.text("放在", "relative to"));
            let anchor = device_picker(
                lang,
                ui,
                "anchor",
                peers,
                &mut self.prefs.anchor,
                moving.id,
                146.,
            );
            let base = anchor.cell;
            for (dir, label) in [
                (Direction::Left, lang.text("左侧", "Left")),
                (Direction::Right, lang.text("右侧", "Right")),
                (Direction::Up, lang.text("上方", "Above")),
                (Direction::Down, lang.text("下方", "Below")),
            ] {
                let occupied = peers.iter().find(|p| p.cell == dir.adjacent(base));
                let current = occupied.is_some_and(|p| p.id == moving.id);
                let mut button = Button::new(text(label, 14., INK));
                if current {
                    button = button
                        .fill(ui.visuals().selection.bg_fill)
                        .stroke(Stroke::new(1.0f32, FOCUS));
                }
                let mut response = ui.add(button);
                if let Some(other) = occupied.filter(|_| !current) {
                    response = response.on_hover_text(match lang {
                        Locale::Zh => format!("与「{}」交换位置", other.name),
                        Locale::En => format!("Swap with {}", other.name),
                    });
                }
                if !current && response.clicked() {
                    self.prefs.moving.clone_from(&moving.identity);
                    self.prefs.anchor.clone_from(&anchor.identity);
                    self.send(Command::Place(moving.id, anchor.id, dir));
                }
            }
        });
    }

    fn manual_fields(&mut self, ui: &mut Ui) {
        let lang = self.locale;
        if self.prefs.host {
            ui.horizontal(|ui| {
                field_label(ui, lang.text("本机地址", "Local IP"), 76.);
                if self.addresses.len() > 1 {
                    ComboBox::from_id_salt("ipv4")
                        .width(165.)
                        .selected_text(text(&self.prefs.ip, 15., ACCENT))
                        .show_ui(ui, |ui| {
                            for addr in &self.addresses {
                                ui.selectable_value(&mut self.prefs.ip, addr.clone(), addr);
                            }
                        });
                    note(ui, lang.text("选择同网段地址", "Same subnet"));
                } else {
                    let address = if self.prefs.ip.is_empty() {
                        lang.text("请查看本机 IPv4", "Check your local IPv4 address")
                    } else {
                        &self.prefs.ip
                    };
                    ui.label(text(address, 15., ACCENT).monospace());
                }
            });
        } else {
            ui.horizontal(|ui| {
                field_label(ui, lang.text("主控地址", "Host IP"), 76.);
                ui.add(
                    TextEdit::singleline(&mut self.prefs.addr)
                        .margin(Margin::symmetric(8, 6))
                        .hint_text("192.168.1.10")
                        .desired_width(f32::INFINITY),
                );
            });
            ui.horizontal(|ui| {
                field_label(ui, lang.text("验证方式", "Verify via"), 76.);
                for (mode, label) in [
                    (ManualMode::Key, lang.text("输入密钥", "Enter key")),
                    (ManualMode::Request, lang.text("主控验证", "Host approval")),
                ] {
                    if ui
                        .radio_value(&mut self.manual, Some(mode), label)
                        .changed()
                    {
                        self.show_key = false;
                        self.error = Message::Empty;
                        self.session = None;
                    }
                }
            });
            if self.manual == Some(ManualMode::Request) {
                return;
            }
        }
        ui.horizontal(|ui| {
            field_label(ui, lang.text("配对密钥", "Pairing key"), 76.);
            let button_width = 64.;
            let buttons = if self.prefs.host { 2. } else { 1. };
            let margin = Margin::symmetric(8, 6);
            let w = ui.available_width()
                - margin.sum().x
                - buttons * (button_width + ui.spacing().item_spacing.x);
            let edit = TextEdit::singleline(if self.prefs.host {
                &mut self.key.value
            } else {
                &mut self.code.value
            })
            .margin(margin)
            .password(!self.show_key)
            .desired_width(w)
            .hint_text(lang.text("粘贴主控机密钥", "Paste the host’s key"));
            ui.add_enabled(!self.prefs.host, edit);
            let mut key_button = |label| {
                ui.add_sized([button_width, 30.], Button::new(text(label, 14., ACCENT)))
                    .clicked()
            };
            if key_button(if self.show_key {
                lang.text("隐藏", "Hide")
            } else {
                lang.text("显示", "Show")
            }) {
                self.show_key = !self.show_key;
            }
            if self.prefs.host
                && key_button(if self.copied.is_some_and(|t| t.elapsed().as_secs() < 2) {
                    lang.text("已复制", "Copied")
                } else {
                    lang.text("复制", "Copy")
                })
            {
                ui.ctx().copy_text(self.key.value.clone());
                self.copied = Some(Instant::now());
            }
        });
        if self.prefs.host && self.show_key {
            ui.monospace(format!(
                "{}\n{}",
                &self.key.value[..32],
                &self.key.value[32..]
            ));
        }
        if self.prefs.host {
            note(
                ui,
                lang.text(
                    "密钥会保留，仅分享给可信设备。",
                    "Share this key only with trusted devices.",
                ),
            );
        }
        self.credential_error(ui);
    }

    fn connection(&mut self, ui: &mut Ui, running: bool, view: &View) {
        let lang = self.locale;
        ui.vertical(|ui| {
            let manual_join = !running && !self.prefs.host && self.manual.is_some();
            if manual_join {
                ui.spacing_mut().item_spacing.y = 4.;
            }
            ui.horizontal(|ui| {
                title(ui, lang.text("设备连接", "Connection"));
                if running {
                    note(
                        ui,
                        if self.prefs.host {
                            lang.text("主控机", "Host")
                        } else {
                            lang.text("接收机", "Receiver")
                        },
                    );
                }
            });
            if !running {
                ui.horizontal(|ui| {
                    let w = ui.available_width() / 2.;
                    ui.spacing_mut().item_spacing.x = 0.;
                    for (host, label) in [
                        (true, lang.text("共享本机键鼠", "Share controls")),
                        (false, lang.text("加入主控机", "Join a host")),
                    ] {
                        let selected = self.prefs.host == host;
                        if tab(ui, w, label, selected) {
                            self.discovery = None;
                            self.manual = None;
                            self.prefs.host = host;
                            self.show_key = false;
                            self.copied = None;
                            #[cfg(target_os = "macos")]
                            {
                                self.access = None;
                            }
                            self.error = Message::Empty;
                            self.session = None;
                        }
                    }
                });
                if !manual_join {
                    ui.add_space(3.);
                }
            }
            ui.horizontal(|ui| {
                field_label(ui, lang.text("本机名称", "Name"), 76.);
                if running {
                    ui.add(Label::new(&self.prefs.name).truncate())
                        .on_hover_text(&self.prefs.name);
                } else {
                    ui.add(
                        TextEdit::singleline(&mut self.prefs.name)
                            .margin(Margin::symmetric(8, 6))
                            .char_limit(24)
                            .desired_width(f32::INFINITY),
                    );
                }
            });
            if !self.prefs.host && !running && self.manual.is_none() {
                self.nearby(ui);
            } else if self.prefs.host {
                self.sharing_status(ui, view, running);
            } else if running {
                ui.horizontal(|ui| {
                    field_label(ui, lang.text("主控地址", "Host IP"), 76.);
                    ui.label(text(&self.prefs.addr, 15., ACCENT).monospace());
                });
            }
            if self.manual.is_some() && (!running || self.prefs.host) {
                self.manual_fields(ui);
            }
            if running {
                let label = if self.prefs.host {
                    lang.text("停止共享", "Stop sharing")
                } else {
                    lang.text("断开连接", "Disconnect")
                };
                if ui
                    .add_sized(
                        [ui.available_width(), 40.],
                        Button::new(text(label, 15., INK)),
                    )
                    .clicked()
                {
                    self.stop();
                }
            } else if self.prefs.host {
                if primary_action(ui, lang.text("开始共享", "Start sharing")) {
                    self.launch(Method::Manual);
                }
            } else if let Some(mode) = self.manual {
                let (label, method) = match mode {
                    ManualMode::Key => (lang.text("连接主控机", "Connect to host"), Method::Manual),
                    ManualMode::Request => (
                        lang.text("请求连接", "Request connection"),
                        Method::Pair(None),
                    ),
                };
                if primary_action(ui, label) {
                    self.launch(method);
                }
            }
            if self.prefs.host || !running {
                let label = match (self.manual.is_some(), self.prefs.host) {
                    (true, true) => lang.text("收起手动配对", "Hide manual pairing"),
                    (true, false) => lang.text("返回附近设备", "Back to nearby hosts"),
                    (false, true) => lang.text("手动配对", "Manual pairing"),
                    (false, false) => lang.text("手动连接", "Connect manually"),
                };
                ui.horizontal(|ui| {
                    if inline_action(ui, label).clicked() {
                        self.manual = self.manual.is_none().then_some(ManualMode::Key);
                        self.show_key = false;
                        self.error = Message::Empty;
                    }
                    if inline_action(ui, Page::Devices.label(lang)).clicked() {
                        self.navigate(Page::Devices);
                    }
                });
            }
            if !self.error.is_empty() {
                ui.colored_label(RED, self.error.render(lang));
            } else if !running && self.session.is_some() {
                ui.colored_label(RED, view.status.render(lang));
            }
            #[cfg(target_os = "macos")]
            if !running
                && matches!(
                    view.status,
                    Message::MacAccess
                        | Message::MacControl
                        | Message::MacMonitor
                        | Message::MacListener
                )
                && inline_action(ui, lang.text("设置权限", "Set up permissions")).clicked()
            {
                self.navigate(Page::General);
            }
        });
    }

    fn credential_error(&self, ui: &mut Ui) {
        if let Some(error) = if self.prefs.host {
            &self.key.error
        } else {
            &self.code.error
        } {
            ui.colored_label(RED, error.render(self.locale));
        }
    }

    fn general(&mut self, ui: &mut Ui, running: bool) {
        let lang = self.locale;
        #[cfg(target_os = "macos")]
        if !running {
            self.permissions(ui);
            divider(ui);
        }
        ui.horizontal(|ui| {
            ui.label(lang.text("界面语言 / Language", "Language / 界面语言"));
            let previous = self.prefs.language;
            ComboBox::from_id_salt("language")
                .width(144.)
                .selected_text(previous.label(lang))
                .show_ui(ui, |ui| {
                    for choice in [Language::System, Language::Chinese, Language::English] {
                        ui.selectable_value(&mut self.prefs.language, choice, choice.label(lang));
                    }
                })
                .response
                .on_hover_text("界面语言 / Language");

            if self.prefs.language != previous {
                self.locale = self.prefs.language.resolve();
                self.save_settings();
                ui.ctx().request_repaint();
            }
        });
        divider(ui);
        let mut enabled = self.autostart;
        if toggle(
            ui,
            &mut enabled,
            lang.text("开机自启动", "Start at login"),
            if self.prefs.host {
                lang.text(
                    "登录时在托盘运行。每次启动应用时，主控机自动开始共享。",
                    "Start in the tray at login. Start sharing whenever the host launches.",
                )
            } else {
                lang.text(
                    "登录时在托盘运行。每次启动应用时，接收机自动连接上次的主控机。",
                    "Start in the tray at login. Reconnect to the last host whenever the receiver launches.",
                )
            },
        ) {
            self.save_settings();
            if !enabled || self.save_error.is_none() {
                match crate::autostart::set(enabled) {
                    Ok(()) => {
                        self.autostart = enabled;
                        self.autostart_error = None;
                    }
                    Err(e) => self.autostart_error = Some(e.to_string()),
                }
            }
        }
        if let Some(error) = &self.autostart_error {
            ui.colored_label(
                RED,
                format!(
                    "{} {error}",
                    lang.text("无法访问系统启动项。", "Cannot access the login item.")
                ),
            );
        }
        if self.autostart && !self.prefs.host && self.prefs.last_host.is_none() {
            note(
                ui,
                lang.text(
                    "请先成功连接一次主控机，以便下次自动连接。",
                    "Connect to a host once to enable automatic reconnection.",
                ),
            );
        }
        divider(ui);
        if self.tray.is_some() {
            toggle(
                ui,
                &mut self.prefs.close_to_tray,
                lang.text(
                    "关闭窗口后在后台运行",
                    "Keep running when the window closes",
                ),
                if cfg!(target_os = "macos") {
                    lang.text(
                        "保留当前连接。点击菜单栏的鼠标图标可重新打开窗口或退出。",
                        "Keep connections active. Use the menu bar pointer icon to reopen or quit.",
                    )
                } else {
                    lang.text(
                        "保留当前连接。右键点击系统托盘的鼠标图标可重新打开窗口或退出。",
                        "Keep connections active. Right-click the tray icon to reopen or quit.",
                    )
                },
            );
        } else {
            note(
                ui,
                lang.text(
                    "托盘图标不可用，关闭窗口将退出应用。",
                    "Tray unavailable. Closing the window will quit the app.",
                ),
            );
        }
        divider(ui);
        title(ui, lang.text("手动配对密钥", "Manual pairing key"));
        note(ui, lang.text(
            "只有选择「输入密钥」时才需要这串密钥。通过「主控验证」或附近设备加入时，核对两边的六位验证码即可。",
            "Only the Enter key option requires this key. For host approval or nearby hosts, compare the six digits on both screens.",
        ));
        if (self.prefs.host || !running)
            && inline_action(
                ui,
                if self.prefs.host {
                    lang.text("查看地址和复制密钥", "View address and copy key")
                } else {
                    lang.text("填写地址和密钥", "Enter host address and key")
                },
            )
            .clicked()
        {
            self.manual = Some(ManualMode::Key);
            self.navigate(Page::Home);
        }
        if running {
            note(
                ui,
                if self.prefs.host {
                    lang.text(
                        "停止共享后可更换密钥。",
                        "Stop sharing to change the pairing key.",
                    )
                } else {
                    lang.text(
                        "断开连接后可忘记密钥。",
                        "Disconnect to forget the pairing key.",
                    )
                },
            );
        } else if self.prefs.host {
            note(
                ui,
                lang.text(
                    "更换后，只有使用这串密钥的接收机需要重新填写。",
                    "Only devices using this manual key will need the new one.",
                ),
            );
            if inline_action(ui, lang.text("更换密钥", "New key")).clicked() {
                self.key.change(Some(rand::random()));
                self.copied = None;
            }
        } else if self.code.value.is_empty() {
            note(
                ui,
                lang.text(
                    "请从主控机的「手动配对」复制密钥。",
                    "Copy the key from Manual pairing on the host.",
                ),
            );
        } else {
            note(
                ui,
                lang.text(
                    "忘记后，下次使用密钥连接时需要重新填写。",
                    "You’ll need to enter the key again next time you use this option.",
                ),
            );
            if inline_action(ui, lang.text("忘记密钥", "Forget key")).clicked() {
                self.code.change(None);
                self.save_settings();
            }
        }
        self.credential_error(ui);
    }

    fn switching(&mut self, ui: &mut Ui) {
        let lang = self.locale;
        let mut changed = false;
        #[cfg(target_os = "linux")]
        if crate::platform::is_wayland() {
            note(ui, lang.text(
                "Wayland 主控需从屏幕边缘穿屏。切到远端后可用快捷键，F10 随时返回。",
                "On Wayland, cross an edge first. Shortcuts work while remote. F10 returns home.",
            ));
        }
        changed |= toggle(
            ui,
            &mut self.prefs.options.edge,
            lang.text("屏幕边缘切换", "Switch at screen edges"),
            lang.text(
                "左右边缘从上往下计，上下边缘从左往右计",
                "Measure from the top or left of each edge",
            ),
        );
        if self.prefs.options.edge {
            ui.horizontal(|ui| {
                let range = &mut self.prefs.options.edge_range;
                ui.label(lang.text("统一触发范围", "Active range"));
                changed |= ui
                    .add(
                        DragValue::new(&mut range.start)
                            .range(0..=range.end - 1)
                            .suffix("%"),
                    )
                    .changed();
                ui.label(lang.text("至", "to"));
                changed |= ui
                    .add(
                        DragValue::new(&mut range.end)
                            .range(range.start + 1..=100)
                            .suffix("%"),
                    )
                    .changed();
                if inline_action(ui, lang.text("整条边", "Full edge")).clicked() {
                    *range = EdgeRange::FULL;
                    changed = true;
                }
            });
        }
        changed |= toggle(
            ui,
            &mut self.prefs.options.hotkeys,
            lang.text("快捷键切换", "Keyboard shortcuts"),
            lang.text(
                "F8 向左   /   F9 向右   /   F10 回到本机",
                "F8 left   /   F9 right   /   F10 back to this computer",
            ),
        );
        changed |= toggle(
            ui,
            &mut self.prefs.options.adapt_shortcuts,
            lang.text("跨系统快捷键适配", "Map shortcuts between systems"),
            lang.text(
                "Windows / Linux 的 Ctrl 对应 Mac Command，Win / Super 对应 Control",
                "Ctrl maps to Mac Command, Win / Super maps to Control",
            ),
        );
        if changed {
            self.send(Command::Update(self.prefs.options));
        }
    }

    fn clipboard(&mut self, ui: &mut Ui, view: &View) {
        let lang = self.locale;
        let mut changed = toggle(
            ui,
            &mut self.prefs.options.clipboard,
            lang.text("同步文本剪贴板", "Sync clipboard text"),
            lang.text(
                "双端开启后同步新复制的文本，包含敏感信息",
                "Enable on both to share text, even sensitive data",
            ),
        );
        changed |= toggle(
            ui,
            &mut self.prefs.options.file_clipboard,
            lang.text("同步文件剪贴板", "Sync clipboard files"),
            lang.text(
                "双端开启后自动传输复制的文件，仅限两台电脑",
                "Copy files between two devices. Enable on both.",
            ),
        );
        if changed {
            self.send(Command::Update(self.prefs.options));
        }
        self.clipboard_status(ui, view);
    }

    fn clipboard_status(&self, ui: &mut Ui, view: &View) {
        let lang = self.locale;
        if !view.file_status.is_empty() {
            ui.label(text(view.file_status.render(lang), 13., ACCENT));
        }
        if view.clipboard_error {
            ui.colored_label(
                RED,
                lang.text(
                    "剪贴板不可用，请关闭后重新开启",
                    "Clipboard unavailable. Turn sync off and back on.",
                ),
            );
        }
    }

    fn connection_hint(&self) -> &'static str {
        let lang = self.locale;
        match (self.prefs.host, self.manual) {
            (false, Some(ManualMode::Request)) => lang.text(
                "主控机开始共享后，即使关闭发现也能收到请求。点击「请求连接」后，核对两边的六位验证码，再在两台电脑上确认。已配对请返回附近设备，点击「连接」。",
                "Start sharing on the host. Discovery can stay off. Request a connection, compare the six digits and approve on both computers. Already paired? Go back to nearby hosts and click Connect.",
            ),
            (false, Some(ManualMode::Key)) => lang.text(
                "从主控机的「手动配对」复制完整密钥，粘贴到左侧。连接后，主控机可以操作本机。",
                "Copy the full key from Manual pairing on the host and paste it on the left. Connecting lets the host control this computer.",
            ),
            (false, None) => lang.text(
                "在主控机上点击「开始共享」，然后从左侧列表选择主控机。连接后，主控机可以操作本机。",
                "Click “Start sharing” on the host, then choose it on the left. Connecting lets the host control this computer.",
            ),
            (true, None) if !self.prefs.discoverable => lang.text(
                "展开「手动配对」查看本机 IPv4 地址。在接收机上选择「手动连接」，输入地址后可请求主控验证或使用密钥连接。",
                "Open Manual pairing to see this computer’s IPv4 address. On the receiver, choose Connect manually and enter the address to request approval or use a key.",
            ),
            (true, Some(_)) => lang.text(
                "接收机输入本机 IPv4 地址后，可选择「主控验证」请求加入。若选择「输入密钥」，请仅向可信设备私下提供完整密钥。",
                "Receivers can request approval using this IPv4 address. For key-based connections, share the full key privately with trusted devices only.",
            ),
            (true, None) => lang.text(
                "在另一台电脑选择「加入主控机」，在这台电脑旁点击「加入」。核对两边的六位验证码，再确认配对。",
                "Choose “Join a host” on the other computer and select this Mac or PC. Compare the six digits before approving on both screens.",
            ),
        }
    }

    fn home(&mut self, ui: &mut Ui, view: &View, running: bool) {
        let columns = ui
            .scope(|ui| {
                let gap = ui.spacing().item_spacing.x;
                ui.spacing_mut().item_spacing.x = 48.;
                ui.columns(2, |cols| {
                    for col in &mut *cols {
                        col.spacing_mut().item_spacing.x = gap;
                    }
                    self.connection(&mut cols[0], running, view);
                    let right = &mut cols[1];
                    self.layout(right, view, running);
                    divider(right);
                    if view.peers.iter().any(|p| p.id != LOCAL) {
                        self.files(right, view);
                    } else {
                        let lang = self.locale;
                        title(
                            right,
                            lang.text("连接另一台电脑", "Connect another computer"),
                        );
                        note(right, self.connection_hint());
                    }
                    self.clipboard_status(right, view);
                });
            })
            .response
            .rect;
        ui.painter().vline(
            columns.center().x,
            columns.y_range(),
            Stroke::new(1.0f32, LINE),
        );
    }

    fn files(&mut self, ui: &mut Ui, view: &View) {
        let lang = self.locale;
        let peers: Vec<_> = view.peers.iter().filter(|p| p.id != LOCAL).collect();
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                title(ui, lang.text("文件传输", "File transfer"));
                let current = device_picker(
                    lang,
                    ui,
                    "target",
                    &view.peers,
                    &mut self.prefs.file_target,
                    LOCAL,
                    120.,
                );
                if ui
                    .add_enabled(
                        !current.progress.busy,
                        Button::new(lang.text("选择文件", "Choose file")),
                    )
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new().pick_file() {
                        self.prefs.file_target.clone_from(&current.identity);
                        self.send(Command::Send(current.id, path));
                    }
                }
            });
            for DeviceView {
                id, name, progress, ..
            } in peers
            {
                if let Some((file, size)) = &progress.offer {
                    ui.label(match lang {
                        Locale::Zh => format!("{name} 发来 {file}（{}）", readable_size(*size)),
                        Locale::En => format!("{name} sent {file} ({})", readable_size(*size)),
                    });
                    ui.horizontal(|ui| {
                        if ui.button(lang.text("另存为…", "Save as…")).clicked() {
                            if let Some(dest) =
                                rfd::FileDialog::new().set_file_name(file).save_file()
                            {
                                self.send(Command::Answer(*id, Some(dest)));
                            }
                        }
                        if ui.button(lang.text("拒绝", "Decline")).clicked() {
                            self.send(Command::Answer(*id, None));
                        }
                    });
                }
                if !progress.status.is_empty() {
                    note(ui, format!("{name} · {}", progress.status.render(lang)));
                }
                if let Some(ratio) = progress.ratio {
                    ui.horizontal(|ui| {
                        ui.visuals_mut().extreme_bg_color = INK;
                        ui.add(
                            ProgressBar::new(ratio)
                                .desired_width(ui.available_width() - 52.)
                                .desired_height(9.)
                                .fill(PROGRESS)
                                .corner_radius(4),
                        );
                        ui.label(text(format!("{}%", (ratio * 100.) as u32), 14., INK).monospace());
                    });
                }
            }
        });
    }
}

impl App {
    fn refresh_session(&mut self) -> (bool, View) {
        let running = self.session.as_ref().is_some_and(Session::running);
        let view = self.session.as_ref().map(Session::view).unwrap_or_default();
        self.update_discovery(running, &view);
        if self.prefs.host {
            for peer in view.peers.iter().filter(|p| p.id != LOCAL) {
                if self.prefs.device_names.get(&peer.identity) != Some(&peer.name) {
                    self.prefs
                        .device_names
                        .insert(peer.identity.clone(), peer.name.clone());
                }
            }
        }
        (running, view)
    }

    fn render(&mut self, ctx: &Context) {
        let refocused = ctx.input(|i| i.events.contains(&Event::WindowFocused(true)));
        if self.prefs.language == Language::System && refocused {
            self.locale = Language::System.resolve();
        }
        let (running, view) = self.refresh_session();
        #[cfg(target_os = "macos")]
        if !running && (refocused || (self.page == Page::Home && self.access.is_none())) {
            self.access = Some(crate::platform::access_report(self.prefs.host));
        }
        self.refresh_tray(running, &view, false);
        if self.page != Page::Home
            && self.hub.prompt().is_none()
            && !ctx.memory(|m| m.any_popup_open() || m.focused().is_some())
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.navigate(Page::Home);
        }
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(PAGE)
                    .inner_margin(Margin::symmetric(28, 18)),
            )
            .show(ctx, |ui| {
                self.header(ui, &view, running);
                if self.pair_storage_error {
                    ui.colored_label(
                        RED,
                        self.locale.text(
                            "设备密钥未能保存或移除，请检查本地 keys 目录的写入权限。",
                            "Could not save or remove device keys. Check write access to the local keys folder.",
                        ),
                    );
                }
                if let Some(error) = &self.save_error {
                    ui.colored_label(RED, error.render(self.locale));
                }
                divider(ui);
                if self.page != Page::Home {
                    let pages = Page::settings(self.prefs.host);
                    ui.horizontal(|ui| {
                        let width = ui.available_width() / pages.len() as f32;
                        ui.spacing_mut().item_spacing.x = 0.;
                        for &page in pages {
                            if tab(ui, width, page.label(self.locale), page == self.page) {
                                self.navigate(page);
                            }
                        }
                    });
                    ui.add_space(12.);
                }
                ScrollArea::vertical()
                    .id_salt(self.page)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.push_id(self.page, |ui| match self.page {
                            Page::Home => self.home(ui, &view, running),
                            Page::General => self.general(ui, running),
                            Page::Devices => self.devices(ui),
                            Page::Screens => self.layout(ui, &view, running),
                            Page::Switching => self.switching(ui),
                            Page::Clipboard => self.clipboard(ui, &view),
                        });
                    });
            });
        if running {
            self.verification(ctx);
        }
        if self.last_save.elapsed() >= Duration::from_millis(350) {
            self.save_settings();
        }

        // The desktop loop polls discovery without painting. Keep the timer
        // during transitions and until deferred settings changes are saved.
        let idle_search = self.page == Page::Home
            && !self.prefs.host
            && self.manual.is_none()
            && !running
            && matches!(self.discovery, Some(Ok(_)))
            && self.saved.as_ref() == Some(&self.prefs);
        if !idle_search {
            ctx.request_repaint_after(Duration::from_millis(if running { 100 } else { 500 }));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.session = None;
        self.save_settings();
    }
}
