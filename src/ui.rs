use crate::{
    router::LOCAL,
    session::{Command, Config, Options, Session, View, PORT},
    transfer::readable_size,
    wire::Id,
};
use eframe::egui::{self, *};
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
    host: bool,
    name: String,
    ip: String,
    addresses: Vec<String>,
    addr: String,
    key: String,
    code: String,
    show_key: bool,
    session: Option<Session>,
    options: Options,
    selected: Id,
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

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup(&cc.egui_ctx);
        let name = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| {
                if cfg!(windows) {
                    "Windows PC".into()
                } else {
                    "Mac".into()
                }
            });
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
        Self {
            host: true,
            name: name.chars().take(24).collect(),
            ip: addresses
                .first()
                .cloned()
                .unwrap_or_else(|| "请查看本机 IPv4".into()),
            addresses,
            addr: String::new(),
            key: hex::encode(rand::random::<[u8; 32]>()),
            code: String::new(),
            show_key: false,
            session: None,
            options: Options {
                edge: true,
                hotkeys: true,
                adapt_shortcuts: true,
                clipboard: false,
                file_clipboard: false,
            },
            selected: LOCAL,
            error: String::new(),
            copied: None,
            #[cfg(target_os = "macos")]
            access: None,
        }
    }
    fn start(&mut self) -> Result<(), String> {
        self.session = None;
        #[cfg(target_os = "macos")]
        {
            self.access = None;
        }
        let name = self.name.trim().to_owned();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("请输入电脑名称".into());
        }
        let (host, key) = if self.host {
            (None, hex::decode(&self.key).unwrap().try_into().unwrap())
        } else {
            let addr = self
                .addr
                .trim()
                .parse::<Ipv4Addr>()
                .map_err(|_| "请输入主控机 IPv4 地址")?;
            let key = hex::decode(self.code.trim())
                .ok()
                .and_then(|v| v.try_into().ok())
                .ok_or("请输入 64 位配对密钥")?;
            (Some(SocketAddr::new(IpAddr::V4(addr), PORT)), key)
        };
        self.session = Some(Session::launch(Config {
            name,
            key,
            host,
            options: self.options,
        }));
        self.selected = LOCAL;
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

    fn layout(&self, ui: &mut Ui, view: &View, running: bool) {
        card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                title(ui, "屏幕排列");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    note(
                        ui,
                        if self.host {
                            "鼠标移到左右边缘，键盘跟随切换"
                        } else {
                            "连接后，主控机可以操作本机键鼠"
                        },
                    );
                });
            });
            let demo = view.peers.len() < 2;
            let mut devices: Vec<_> = view
                .peers
                .iter()
                .map(|(id, n, _)| (*id, n.clone()))
                .collect();
            if demo {
                devices = vec![
                    (LOCAL, self.name.clone()),
                    (
                        1,
                        if self.host {
                            "等待加入".into()
                        } else {
                            "主控机".into()
                        },
                    ),
                ];
                if !self.host {
                    devices.reverse();
                }
            }
            let width = ui.available_width();
            ScrollArea::horizontal().id_salt("displays").show(ui, |ui| {
                let count = devices.len();
                let pitch = (width / count as f32).clamp(170., 245.);
                let (r, _) = ui.allocate_exact_size(
                    vec2(width.max(count as f32 * pitch), 148.),
                    Sense::hover(),
                );
                let p = ui.painter();
                let first = r.center().x - (count - 1) as f32 * pitch / 2.;
                let y = r.top() + 50.;
                p.line_segment(
                    [pos2(first, y), pos2(first + (count - 1) as f32 * pitch, y)],
                    Stroke::new(1.5f32, LINE),
                );
                for (i, (id, name)) in devices.iter().enumerate() {
                    let x = first + i as f32 * pitch;
                    let active = if demo {
                        *id == LOCAL
                    } else {
                        *id == view.active
                    };
                    let rect = Rect::from_center_size(pos2(x, y), vec2(140., 84.));
                    let color = if active {
                        TEAL
                    } else {
                        Color32::from_rgb(140, 162, 174)
                    };
                    p.rect_filled(rect, 8, if active { PALE } else { BG });
                    p.rect_stroke(rect, 8, Stroke::new(2.0f32, color), StrokeKind::Inside);
                    p.line_segment(
                        [pos2(x, y + 42.), pos2(x, y + 49.)],
                        Stroke::new(3.0f32, color),
                    );
                    p.line_segment(
                        [pos2(x - 16., y + 49.), pos2(x + 16., y + 49.)],
                        Stroke::new(3.0f32, color),
                    );
                    if active {
                        cursor(p, pos2(x - 10., y - 13.), 1.24, TEAL);
                    } else {
                        p.text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            if demo { "+" } else { "•••" },
                            FontId::proportional(23.),
                            MUTED,
                        );
                    }
                    let mut label: String = name.chars().take(13).collect();
                    if label.len() < name.len() {
                        label.push('…');
                    }
                    p.text(
                        pos2(x, y + 68.),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(14.),
                        INK,
                    );
                    let subtitle = if *id == LOCAL {
                        "本机"
                    } else if demo {
                        "尚未连接"
                    } else if self.host {
                        "接收机"
                    } else {
                        "主控机"
                    };
                    p.text(
                        pos2(x, y + 88.),
                        Align2::CENTER_CENTER,
                        subtitle,
                        FontId::proportional(12.),
                        color,
                    );
                    if running && self.host && !demo {
                        for dir in [-1, 1] {
                            if (0..count as i32).contains(&(i as i32 + dir)) {
                                let area = Rect::from_center_size(
                                    pos2(x + dir as f32 * 52., y),
                                    vec2(25., 32.),
                                );
                                let res = ui
                                    .interact(area, IdForUi::new(("swap", id, dir)), Sense::click())
                                    .on_hover_text("调整位置");
                                p.text(
                                    area.center(),
                                    Align2::CENTER_CENTER,
                                    if dir < 0 { "‹" } else { "›" },
                                    FontId::proportional(24.),
                                    if res.hovered() { INK } else { TEAL },
                                );
                                if res.clicked() {
                                    self.send(Command::Reorder(*id, dir));
                                }
                            }
                        }
                    }
                }
            });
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
                        let selected = self.host == host;
                        if ui
                            .add_sized(
                                [w, 34.],
                                Button::new(text(label, 14., if selected { TEAL } else { MUTED }))
                                    .fill(if selected { PALE } else { BG })
                                    .corner_radius(7),
                            )
                            .clicked()
                        {
                            self.host = host;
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
                        TextEdit::singleline(&mut self.name)
                            .char_limit(24)
                            .desired_width(f32::INFINITY),
                    );
                });
            });
            if self.host {
                ui.horizontal(|ui| {
                    ui.label("本机地址");
                    if self.addresses.len() > 1 {
                        ComboBox::from_id_salt("ipv4")
                            .width(165.)
                            .selected_text(text(&self.ip, 15., TEAL))
                            .show_ui(ui, |ui| {
                                for addr in &self.addresses {
                                    ui.selectable_value(&mut self.ip, addr.clone(), addr);
                                }
                            });
                        note(ui, "选择同网段地址");
                    } else {
                        ui.label(text(&self.ip, 16., TEAL).strong());
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label("主控地址");
                    ui.add_enabled(
                        !running,
                        TextEdit::singleline(&mut self.addr)
                            .hint_text("192.168.1.10")
                            .desired_width(f32::INFINITY),
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.label("配对密钥");
                let w = ui.available_width() - if self.host { 135. } else { 66. };
                let edit = TextEdit::singleline(if self.host {
                    &mut self.key
                } else {
                    &mut self.code
                })
                .password(!self.show_key)
                .desired_width(w)
                .hint_text("粘贴主控机密钥");
                ui.add_enabled(!self.host && !running, edit);
                if ui
                    .small_button(if self.show_key { "隐藏" } else { "显示" })
                    .clicked()
                {
                    self.show_key = !self.show_key;
                }
                if self.host
                    && ui
                        .small_button(if self.copied.is_some_and(|t| t.elapsed().as_secs() < 2) {
                            "已复制"
                        } else {
                            "复制"
                        })
                        .clicked()
                {
                    ui.ctx().copy_text(self.key.clone());
                    self.copied = Some(Instant::now());
                }
            });
            if self.host {
                if self.show_key {
                    ui.monospace(format!("{}\n{}", &self.key[..32], &self.key[32..]));
                }
                note(ui, "在其他电脑输入此地址和密钥。仅分享给可信设备。");
            } else {
                note(ui, "连接即允许主控机操作本机，随时可断开。");
            }
            if running {
                if action(
                    ui,
                    if self.host {
                        "停止共享"
                    } else {
                        "断开连接"
                    },
                    INK,
                ) {
                    self.session = None;
                    self.key = hex::encode(rand::random::<[u8; 32]>());
                    self.show_key = false;
                    self.error.clear();
                }
            } else if action(
                ui,
                if self.host {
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
            self.access = Some(platform::access_report(self.host));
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
            if self.host {
                changed |= toggle(
                    ui,
                    &mut self.options.edge,
                    "屏幕边缘切换",
                    "移到主显示器的左侧或右侧",
                );
                changed |= toggle(
                    ui,
                    &mut self.options.hotkeys,
                    "快捷键切换",
                    "F8 向左   /   F9 向右   /   F10 回到本机",
                );
                changed |= toggle(
                    ui,
                    &mut self.options.adapt_shortcuts,
                    "跨系统快捷键适配",
                    "Windows Ctrl 对应 Mac Command，Win 对应 Control",
                );
            }
            changed |= toggle(
                ui,
                &mut self.options.clipboard,
                "同步文本剪贴板",
                "双端开启后同步新复制的文本，包含敏感信息",
            );
            changed |= toggle(
                ui,
                &mut self.options.file_clipboard,
                "同步文件剪贴板",
                "双端开启后自动传输复制的文件，仅限两台电脑",
            );
            if !view.file_status.is_empty() {
                ui.label(text(&view.file_status, 13., TEAL));
            }
            if changed {
                self.send(Command::Update(self.options));
            }
            if view.clipboard_error {
                ui.colored_label(RED, "剪贴板不可用，请关闭后重新开启");
            }
            if self.host && view.active != LOCAL && ui.button("立即回到本机  F10").clicked() {
                self.send(Command::Home);
            }
        });
    }

    fn files(&mut self, ui: &mut Ui, view: &View) {
        let peers: Vec<_> = view.peers.iter().filter(|p| p.0 != LOCAL).collect();
        card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                title(ui, "文件传输");
                if peers.is_empty() {
                    note(ui, "连接后即可发送文件");
                    return;
                }
                if !peers.iter().any(|p| p.0 == self.selected) {
                    self.selected = peers[0].0;
                }
                let current = peers.iter().find(|p| p.0 == self.selected).unwrap();
                ComboBox::from_id_salt("target")
                    .width(120.)
                    .selected_text(current.1.chars().take(12).collect::<String>())
                    .show_ui(ui, |ui| {
                        for p in &peers {
                            ui.selectable_value(&mut self.selected, p.0, &p.1);
                        }
                    });
                if ui
                    .add_enabled(!current.2.busy, Button::new("选择文件"))
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new().pick_file() {
                        self.send(Command::Send(self.selected, path));
                    }
                }
            });
            for (id, name, progress) in peers {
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
use egui::Id as IdForUi;

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let running = self.session.as_ref().is_some_and(Session::running);
        let view = self.session.as_ref().map(Session::view).unwrap_or_default();
        ctx.request_repaint_after(Duration::from_millis(if running { 100 } else { 500 }));
        CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(24))
            .show(ctx, |ui| {
                self.header(ui, &view, running);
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
    }
}
