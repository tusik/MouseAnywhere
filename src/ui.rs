use crate::{
    router::{Cell, Direction, EdgeRange, EdgeRules, ScreenEdge, LOCAL},
    session::{Command, Config, DeviceView, Session, View, PORT},
    settings::{self, Credential, Preferences, SharedPositions},
    transfer::readable_size,
    wire::Id,
};
use eframe::egui::*;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::{Duration, Instant},
};

const TEAL: Color32 = Color32::from_rgb(0, 111, 100);
const INK: Color32 = Color32::from_rgb(23, 43, 55);
const MUTED: Color32 = Color32::from_rgb(84, 106, 119);
const LINE: Color32 = Color32::from_rgb(217, 228, 231);
const PALE: Color32 = Color32::from_rgb(224, 245, 239);
const BG: Color32 = Color32::from_rgb(244, 248, 249);
const WHITE: Color32 = Color32::WHITE;
const RED: Color32 = Color32::from_rgb(172, 50, 40);

pub struct App {
    prefs: Preferences,
    saved: Option<Preferences>,
    positions: SharedPositions,
    path: Option<std::path::PathBuf>,
    last_save: Instant,
    save_error: Option<String>,
    addresses: Vec<String>,
    key: Credential,
    code: Credential,
    show_key: bool,
    session: Option<Session>,
    error: String,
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
    let mut v = Visuals::light();
    v.override_text_color = Some(INK);
    v.widgets.inactive.bg_fill = BG;
    v.widgets.inactive.weak_bg_fill = BG;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0f32, LINE);
    v.widgets.hovered.weak_bg_fill = PALE;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0f32, TEAL);
    v.extreme_bg_color = BG;
    v.selection.bg_fill = TEAL;
    v.selection.stroke = Stroke::new(1.0f32, WHITE);
    v.text_cursor.stroke.color = TEAL;
    v.panel_fill = BG;
    ctx.set_theme(Theme::Light);
    ctx.all_styles_mut(|s| {
        s.visuals = v.clone();
        s.spacing.item_spacing = vec2(9., 9.);
        s.spacing.button_padding = vec2(12., 7.);
        s.spacing.interact_size.y = 30.;
        for t in [TextStyle::Body, TextStyle::Button] {
            s.text_styles.insert(t, FontId::proportional(15.));
        }
    });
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
fn card() -> Frame {
    Frame::new()
        .fill(WHITE)
        .inner_margin(20)
        .corner_radius(14)
        .stroke(Stroke::new(1.0f32, LINE))
}
fn action(ui: &mut Ui, label: &str, color: Color32) -> bool {
    ui.add_sized(
        [ui.available_width(), 40.],
        Button::new(text(label, 15., WHITE).strong())
            .fill(color)
            .corner_radius(8),
    )
    .clicked()
}
fn toggle(ui: &mut Ui, checked: &mut bool, label: &str, detail: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if response.clicked() {
        *checked = !*checked;
    }
    let p = ui.painter();
    let r = Rect::from_center_size(pos2(rect.right() - 20., rect.center().y), vec2(40., 23.));
    p.rect_filled(
        r,
        12,
        if *checked {
            TEAL
        } else {
            Color32::from_rgb(182, 197, 205)
        },
    );
    p.circle_filled(
        r.center() + vec2(if *checked { 8.5 } else { -8.5 }, 0.),
        8.5,
        WHITE,
    );
    p.text(
        rect.left_top(),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(15.),
        INK,
    );
    p.text(
        rect.left_bottom(),
        Align2::LEFT_BOTTOM,
        detail,
        FontId::proportional(12.5),
        MUTED,
    );
    response.clicked()
}
fn cursor(p: &Painter, at: Pos2, scale: f32, color: Color32) {
    let pts = [
        (0., 0.),
        (4., 19.),
        (8., 13.),
        (14., 20.),
        (17., 17.),
        (11., 10.),
        (18., 8.),
    ];
    let points: Vec<_> = pts.iter().map(|&(x, y)| at + vec2(x, y) * scale).collect();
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
        Stroke::new(4.0f32, Color32::from_rgb(0, 178, 144)),
    );
}

fn side_name(side: Direction) -> &'static str {
    match side {
        Direction::Left => "左边",
        Direction::Right => "右边",
        Direction::Up => "上边",
        Direction::Down => "下边",
    }
}

fn short_label(s: &str, limit: usize) -> String {
    let mut label: String = s.chars().take(limit).collect();
    if label.len() < s.len() {
        label.push('…');
    }
    label
}

fn side_picker(ui: &mut Ui, key: &str, side: &mut Direction) -> bool {
    let old = *side;
    ComboBox::from_id_salt(key)
        .width(74.)
        .selected_text(side_name(old))
        .show_ui(ui, |ui| {
            for d in Direction::ALL {
                ui.selectable_value(side, d, side_name(d));
            }
        });
    old != *side
}

// A temporary fallback while the preferred computer is offline must not
// replace the user's selection when devices connect in a different order.
fn device_picker<'a>(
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
            "本机"
        } else {
            p.name.as_str()
        }
    };
    ComboBox::from_id_salt(key)
        .width(width)
        .selected_text(label(current).chars().take(8).collect::<String>())
        .show_ui(ui, |ui| {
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
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup(&cc.egui_ctx);
        let loaded =
            settings::path().and_then(|path| Preferences::load(&path).map(|prefs| (path, prefs)));
        let (path, mut prefs, save_error) = match loaded {
            Ok((path, prefs)) => (Some(path), prefs, None),
            Err(e) => (
                None,
                Preferences::default(),
                Some(format!("无法读取设置，本次使用默认值并保留原文件。{e}")),
            ),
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
            prefs.ip = addresses
                .first()
                .cloned()
                .unwrap_or_else(|| "请查看本机 IPv4".into());
        }
        let mut app = Self {
            path,
            save_error,
            positions: std::sync::Arc::new(std::sync::Mutex::new(prefs.positions.clone())),
            prefs,
            saved: None,
            last_save: Instant::now(),
            addresses,
            key: Credential::load(true),
            code: Credential::load(false),
            show_key: false,
            session: None,
            error: String::new(),
            copied: None,
            #[cfg(target_os = "macos")]
            access: None,
        };
        app.save_settings();
        app
    }
    fn save_settings(&mut self) {
        self.last_save = Instant::now();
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
            Err(e) => self.save_error = Some(format!("设置未保存。{e}")),
        }
    }
    fn start(&mut self) -> Result<(), String> {
        self.session = None;
        #[cfg(target_os = "macos")]
        {
            self.access = None;
        }
        let name = self.prefs.name.trim().to_owned();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("请输入电脑名称".into());
        }
        let (host, key) = if self.prefs.host {
            (
                None,
                settings::parse_key(&self.key.value).ok_or("本机密钥无效")?,
            )
        } else {
            let addr = self
                .prefs
                .addr
                .trim()
                .parse::<Ipv4Addr>()
                .map_err(|_| "请输入主控机 IPv4 地址")?;
            let key = settings::parse_key(&self.code.value).ok_or("请输入 64 位配对密钥")?;
            (Some(SocketAddr::new(IpAddr::V4(addr), PORT)), key)
        };
        self.save_settings();
        self.session = Some(Session::launch(Config {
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
    fn header(&self, ui: &mut Ui, view: &View, running: bool) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(38., 38.), Sense::hover());
            ui.painter().rect_filled(r, 11, TEAL);
            cursor(ui.painter(), r.min + vec2(9., 8.), 1.1, WHITE);
            ui.label(text("MouseAnywhere", 23., INK).strong());
            ui.label(text(crate::VERSION, 14., MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                Frame::new()
                    .corner_radius(20)
                    .inner_margin(Margin::symmetric(13, 7))
                    .fill(if running { PALE } else { WHITE })
                    .show(ui, |ui| {
                        ui.label(text(
                            if running {
                                format!("●  {}", view.status)
                            } else {
                                "●  未连接".into()
                            },
                            13.,
                            if running { TEAL } else { MUTED },
                        ));
                    });
            });
        });
    }

    fn layout(&mut self, ui: &mut Ui, view: &View, running: bool) {
        card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let editable = running && self.prefs.host && view.peers.len() >= 2;
            ui.horizontal(|ui| {
                title(
                    ui,
                    if self.prefs.host {
                        "屏幕排列"
                    } else {
                        "连接示意"
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if editable && ui.small_button("恢复横排").clicked() {
                        self.send(Command::ResetLayout);
                    }
                    note(
                        ui,
                        if editable && !self.prefs.options.edge {
                            "屏幕边缘切换已关闭"
                        } else if editable {
                            "绿色线段表示鼠标可穿过的区域"
                        } else if self.prefs.host {
                            "连接后可为每条边指定目标电脑"
                        } else {
                            "电脑方位由主控机设置"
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
                            "等待加入",
                            self.prefs.options.default_side.adjacent((0, 0)),
                        )
                    } else {
                        (1, "主控机", (-1, 0))
                    },
                ]
            } else {
                view.peers
                    .iter()
                    .map(|p| (p.id, p.name.as_str(), p.cell))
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
            let pitch = vec2((width / cols).clamp(162., 230.), 94.);
            ScrollArea::both()
                .id_salt("displays")
                .max_height(290.)
                .show(ui, |ui| {
                    let size = vec2(width.max(cols * pitch.x), (rows * pitch.y).max(112.));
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
                                    && (!editable
                                        || view.routes.contains(&(id, dir, d.0, dir.opposite())))
                            }) {
                                p.line_segment(
                                    [center(cell), center(next)],
                                    Stroke::new(2.0f32, LINE),
                                );
                            }
                        }
                    }
                    for &(id, name, cell) in &devices {
                        let active = id == view.active;
                        let at = center(cell);
                        let rect = Rect::from_center_size(at, vec2(142., 68.));
                        let color = if active {
                            TEAL
                        } else {
                            Color32::from_rgb(140, 162, 174)
                        };
                        p.rect_filled(rect, 8, if active { PALE } else { BG });
                        p.rect_stroke(rect, 8, Stroke::new(2.0f32, color), StrokeKind::Inside);
                        let foot = rect.center_bottom() + vec2(0., 6.);
                        p.line_segment([rect.center_bottom(), foot], Stroke::new(3.0f32, color));
                        p.line_segment(
                            [foot - vec2(14., 0.), foot + vec2(14., 0.)],
                            Stroke::new(3.0f32, color),
                        );
                        let subtitle = if id == LOCAL {
                            "本机"
                        } else if demo {
                            "尚未连接"
                        } else if self.prefs.host {
                            "接收机"
                        } else {
                            "主控机"
                        };
                        p.text(
                            at - vec2(0., 11.),
                            Align2::CENTER_CENTER,
                            short_label(name, 8),
                            FontId::proportional(14.),
                            INK,
                        );
                        p.text(
                            at + vec2(0., 12.),
                            Align2::CENTER_CENTER,
                            subtitle,
                            FontId::proportional(12.),
                            if active { TEAL } else { MUTED },
                        );
                        if active {
                            cursor(p, at + vec2(38., 5.), 0.76, TEAL);
                        }
                        if editable && self.prefs.options.edge {
                            for dir in Direction::ALL {
                                if view.routes.iter().any(|r| r.0 == id && r.1 == dir) {
                                    mark_edge(p, rect, dir, self.prefs.options.edge_range);
                                }
                            }
                        }
                        if editable
                            && id != LOCAL
                            && ui
                                .interact(rect, ui.id().with(("display", id)), Sense::click())
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text(format!("设置「{name}」的方位"))
                                .clicked()
                        {
                            let peer = view.peers.iter().find(|p| p.id == id).unwrap();
                            self.prefs.moving.clone_from(&peer.identity);
                        }
                    }
                });
            if editable {
                self.placement_controls(ui, view);
            }
            if self.prefs.host {
                self.edge_controls(ui, view);
            }
            if let Some(name) = &view.unreachable {
                ui.colored_label(
                    RED,
                    format!("鼠标无法从本机移到「{name}」。请检查穿屏边缘或调整屏幕排列。"),
                );
            }
        });
    }

    fn edge_controls(&mut self, ui: &mut Ui, view: &View) {
        for peer in view.peers.iter().filter(|p| p.id != LOCAL) {
            if self.prefs.device_names.get(&peer.identity) != Some(&peer.name) {
                self.prefs
                    .device_names
                    .insert(peer.identity.clone(), peer.name.clone());
            }
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            title(ui, "穿屏边缘");
            ui.label("新电脑默认在本机");
            if side_picker(ui, "new_side", &mut self.prefs.options.default_side) {
                self.send(Command::Update(self.prefs.options));
            }
            note(ui, "仅用于首次连接，已配对电脑沿用上次设置");
        });
        if self.prefs.device_names.is_empty() {
            return;
        }
        let mut names = vec![(String::new(), "本机".to_owned())];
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
                label = format!("离线 · {label}");
            }
            names.push((key.clone(), label));
        }
        let label = |key: &str| {
            names
                .iter()
                .find(|(k, _)| k == key)
                .map_or("未知电脑", |(_, n)| n.as_str())
        };
        let previous = self.prefs.edges.clone();
        let rules = &mut self.prefs.edges;
        let source = &mut self.prefs.edge_source;
        ui.horizontal_wrapped(|ui| {
            ui.label("从");
            ComboBox::from_id_salt("edge_source")
                .width(145.)
                .selected_text(short_label(label(source), 10))
                .show_ui(ui, |ui| {
                    for (key, name) in &names {
                        ui.selectable_value(source, key.clone(), name);
                    }
                });
            ui.label("移出");
            note(ui, "指定目标和进入边后可原路返回，优先于屏幕排列");
            if ui.small_button("全部按排列").clicked() {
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
                    "不切换".to_owned()
                } else if let Some(target) = &automatic {
                    format!("自动 · {}", label(&target.device))
                } else {
                    "按排列".to_owned()
                };
                cols[i % 2].push_id(side as u8, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(side_name(side));
                        ComboBox::from_id_salt("target_edge")
                            .width(142.)
                            .selected_text(short_label(&title, 8))
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(!disabled && paired.is_none(), "按排列")
                                    .clicked()
                                {
                                    rules.clear(&edge);
                                }
                                if ui.selectable_label(disabled, "不切换").clicked() {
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
                            ui.label("从");
                            if side_picker(ui, "incoming", &mut target.side) {
                                rules.pair(edge, target);
                            }
                            ui.label("进入");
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
        let peers = &view.peers;
        ui.horizontal_wrapped(|ui| {
            ui.label("将");
            let moving = device_picker(ui, "moving", peers, &mut self.prefs.moving, LOCAL, 146.);
            ui.label("放在");
            let anchor =
                device_picker(ui, "anchor", peers, &mut self.prefs.anchor, moving.id, 146.);
            let base = anchor.cell;
            for (dir, label) in [
                (Direction::Left, "左侧"),
                (Direction::Right, "右侧"),
                (Direction::Up, "上方"),
                (Direction::Down, "下方"),
            ] {
                let occupied = peers.iter().find(|p| p.cell == dir.adjacent(base));
                let current = occupied.is_some_and(|p| p.id == moving.id);
                let button = Button::new(text(label, 14., if current { WHITE } else { INK }))
                    .fill(if current { TEAL } else { BG });
                let mut response = ui.add(button);
                if let Some(other) = occupied.filter(|_| !current) {
                    response = response.on_hover_text(format!("与「{}」交换位置", other.name));
                }
                if !current && response.clicked() {
                    self.prefs.moving.clone_from(&moving.identity);
                    self.prefs.anchor.clone_from(&anchor.identity);
                    self.send(Command::Place(moving.id, anchor.id, dir));
                }
            }
        });
    }

    fn connection(&mut self, ui: &mut Ui, running: bool, view: &View) {
        card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            title(ui, "设备连接");
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 9.) / 2.;
                    for (host, label) in [(true, "共享本机键鼠"), (false, "加入主控机")]
                    {
                        let selected = self.prefs.host == host;
                        if ui
                            .add_sized(
                                [w, 34.],
                                Button::new(text(label, 14., if selected { TEAL } else { MUTED }))
                                    .fill(if selected { PALE } else { BG })
                                    .corner_radius(7),
                            )
                            .clicked()
                        {
                            self.prefs.host = host;
                            self.show_key = false;
                            self.copied = None;
                            #[cfg(target_os = "macos")]
                            {
                                self.access = None;
                            }
                            self.error.clear();
                            self.session = None;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("本机名称");
                    ui.add(
                        TextEdit::singleline(&mut self.prefs.name)
                            .char_limit(24)
                            .desired_width(f32::INFINITY),
                    );
                });
            });
            if self.prefs.host {
                ui.horizontal(|ui| {
                    ui.label("本机地址");
                    if self.addresses.len() > 1 {
                        ComboBox::from_id_salt("ipv4")
                            .width(165.)
                            .selected_text(text(&self.prefs.ip, 15., TEAL))
                            .show_ui(ui, |ui| {
                                for addr in &self.addresses {
                                    ui.selectable_value(&mut self.prefs.ip, addr.clone(), addr);
                                }
                            });
                        note(ui, "选择同网段地址");
                    } else {
                        ui.label(text(&self.prefs.ip, 16., TEAL).strong());
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label("主控地址");
                    ui.add_enabled(
                        !running,
                        TextEdit::singleline(&mut self.prefs.addr)
                            .hint_text("192.168.1.10")
                            .desired_width(f32::INFINITY),
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.label("配对密钥");
                let w = ui.available_width() - if self.prefs.host { 135. } else { 66. };
                let edit = TextEdit::singleline(if self.prefs.host {
                    &mut self.key.value
                } else {
                    &mut self.code.value
                })
                .password(!self.show_key)
                .desired_width(w)
                .hint_text("粘贴主控机密钥");
                ui.add_enabled(!self.prefs.host && !running, edit);
                if ui
                    .small_button(if self.show_key { "隐藏" } else { "显示" })
                    .clicked()
                {
                    self.show_key = !self.show_key;
                }
                if self.prefs.host
                    && ui
                        .small_button(if self.copied.is_some_and(|t| t.elapsed().as_secs() < 2) {
                            "已复制"
                        } else {
                            "复制"
                        })
                        .clicked()
                {
                    ui.ctx().copy_text(self.key.value.clone());
                    self.copied = Some(Instant::now());
                }
            });
            if self.prefs.host {
                if self.show_key {
                    ui.monospace(format!(
                        "{}\n{}",
                        &self.key.value[..32],
                        &self.key.value[32..]
                    ));
                }
                ui.horizontal_wrapped(|ui| {
                    note(ui, "密钥会保留，仅分享给可信设备。");
                    if !running
                        && ui
                            .small_button("更换密钥")
                            .on_hover_text("立即生成新密钥，所有接收机需重新配对")
                            .clicked()
                    {
                        self.key.value = hex::encode(rand::random::<crate::wire::Key>());
                        self.key.save();
                        self.copied = None;
                        self.show_key = false;
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    note(ui, "连接即允许主控机操作本机。");
                    if !running
                        && !self.code.value.is_empty()
                        && ui.small_button("忘记密钥").clicked()
                    {
                        self.code.value.clear();
                        self.code.save();
                        self.show_key = false;
                    }
                });
            }
            if let Some(error) = if self.prefs.host {
                self.key.error
            } else {
                self.code.error
            } {
                ui.colored_label(RED, error);
            }
            if running {
                if action(
                    ui,
                    if self.prefs.host {
                        "停止共享"
                    } else {
                        "断开连接"
                    },
                    INK,
                ) {
                    self.session = None;
                    self.save_settings();
                    self.show_key = false;
                    self.error.clear();
                }
            } else if action(
                ui,
                if self.prefs.host {
                    "开始共享"
                } else {
                    "连接主控机"
                },
                TEAL,
            ) {
                self.error = self.start().err().unwrap_or_default();
            }
            if !self.error.is_empty() {
                ui.colored_label(RED, &self.error);
            } else if !running && self.session.is_some() {
                ui.colored_label(RED, &view.status);
            }
            #[cfg(target_os = "macos")]
            if !running {
                self.permissions(ui);
            }
        });
    }

    #[cfg(target_os = "macos")]
    fn permissions(&mut self, ui: &mut Ui) {
        use crate::platform;
        let mut refresh = ui.button("检查权限").clicked();
        if let Some(report) = &self.access {
            let status = |allowed| if allowed { "通过" } else { "未通过" };
            note(
                ui,
                format!(
                    "键鼠控制 {}  ·  辅助功能 {}",
                    status(report.post),
                    status(report.accessibility)
                ),
            );
            if let Some(listen) = report.listen {
                note(
                    ui,
                    format!("输入监控 {}  ·  主控以实际监听结果为准", status(listen)),
                );
            } else if report.post {
                ui.colored_label(TEAL, "接收端所需权限已通过，可以连接主控机。");
            } else if report.accessibility {
                note(ui, "辅助功能已开启，但 macOS 尚未允许本程序发送键鼠事件。");
            }
            ui.add(Label::new(format!("正在运行\n{}", report.executable.display())).wrap());
            if !report.post && report.executable.ends_with("Contents/MacOS/MouseAnywhere") {
                note(
                    ui,
                    "若开关已开启仍失败，请退出应用，移除旧授权，重新添加上述路径对应的 .app。",
                );
            } else if !report.post {
                note(
                    ui,
                    "当前直接运行了可执行文件。建议从访达打开已授权的 MouseAnywhere.app。",
                );
            }
            if !report.post && ui.button("向系统申请键鼠控制权限").clicked() {
                platform::request_post_access();
                refresh = true;
            }
        }
        if refresh {
            self.access = Some(platform::access_report(self.prefs.host));
            if self.session.as_ref().is_some_and(|s| !s.running()) {
                self.session = None;
            }
        }
    }

    fn options(&mut self, ui: &mut Ui, view: &View) {
        card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            title(ui, "流转设置");
            let mut changed = false;
            if self.prefs.host {
                changed |= toggle(
                    ui,
                    &mut self.prefs.options.edge,
                    "屏幕边缘切换",
                    "左右边缘从上往下计，上下边缘从左往右计",
                );
                if self.prefs.options.edge {
                    ui.horizontal(|ui| {
                        let range = &mut self.prefs.options.edge_range;
                        ui.label("统一触发范围");
                        changed |= ui
                            .add(
                                DragValue::new(&mut range.start)
                                    .range(0..=range.end - 1)
                                    .suffix("%"),
                            )
                            .changed();
                        ui.label("至");
                        changed |= ui
                            .add(
                                DragValue::new(&mut range.end)
                                    .range(range.start + 1..=100)
                                    .suffix("%"),
                            )
                            .changed();
                        if ui.small_button("整条边").clicked() {
                            *range = EdgeRange::FULL;
                            changed = true;
                        }
                    });
                }
                changed |= toggle(
                    ui,
                    &mut self.prefs.options.hotkeys,
                    "快捷键切换",
                    "F8 向左   /   F9 向右   /   F10 回到本机",
                );
                changed |= toggle(
                    ui,
                    &mut self.prefs.options.adapt_shortcuts,
                    "跨系统快捷键适配",
                    "Windows Ctrl 对应 Mac Command，Win 对应 Control",
                );
            }
            changed |= toggle(
                ui,
                &mut self.prefs.options.clipboard,
                "同步文本剪贴板",
                "双端开启后同步新复制的文本，包含敏感信息",
            );
            changed |= toggle(
                ui,
                &mut self.prefs.options.file_clipboard,
                "同步文件剪贴板",
                "双端开启后自动传输复制的文件，仅限两台电脑",
            );
            if !view.file_status.is_empty() {
                ui.label(text(&view.file_status, 13., TEAL));
            }
            if changed {
                self.send(Command::Update(self.prefs.options));
            }
            if view.clipboard_error {
                ui.colored_label(RED, "剪贴板不可用，请关闭后重新开启");
            }
            if self.prefs.host && view.active != LOCAL && ui.button("立即回到本机  F10").clicked()
            {
                self.send(Command::Home);
            }
        });
    }

    fn files(&mut self, ui: &mut Ui, view: &View) {
        let peers: Vec<_> = view.peers.iter().filter(|p| p.id != LOCAL).collect();
        card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                title(ui, "文件传输");
                if peers.is_empty() {
                    note(ui, "连接后即可发送文件");
                    return;
                }
                let current = device_picker(
                    ui,
                    "target",
                    &view.peers,
                    &mut self.prefs.file_target,
                    LOCAL,
                    120.,
                );
                if ui
                    .add_enabled(!current.progress.busy, Button::new("选择文件"))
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
                    ui.label(format!("{name} 发来 {file}（{}）", readable_size(*size)));
                    ui.horizontal(|ui| {
                        if ui.button("另存为…").clicked() {
                            if let Some(dest) =
                                rfd::FileDialog::new().set_file_name(file).save_file()
                            {
                                self.send(Command::Answer(*id, Some(dest)));
                            }
                        }
                        if ui.button("拒绝").clicked() {
                            self.send(Command::Answer(*id, None));
                        }
                    });
                }
                if !progress.status.is_empty() {
                    note(ui, format!("{name} · {}", progress.status));
                }
                if let Some(ratio) = progress.ratio {
                    ui.add(ProgressBar::new(ratio).fill(TEAL).show_percentage());
                }
            }
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let running = self.session.as_ref().is_some_and(Session::running);
        let view = self.session.as_ref().map(Session::view).unwrap_or_default();
        ctx.request_repaint_after(Duration::from_millis(if running { 100 } else { 500 }));
        CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(24))
            .show(ctx, |ui| {
                self.header(ui, &view, running);
                if let Some(error) = &self.save_error {
                    ui.colored_label(RED, error);
                }
                ui.add_space(5.);
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.layout(ui, &view, running);
                        ui.add_space(4.);
                        ui.columns(2, |cols| {
                            self.connection(&mut cols[0], running, &view);
                            self.options(&mut cols[1], &view);
                            self.files(&mut cols[1], &view);
                        });
                    });
            });
        if self.last_save.elapsed() >= Duration::from_millis(350) {
            self.save_settings();
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.session = None;
        self.save_settings();
    }
}
