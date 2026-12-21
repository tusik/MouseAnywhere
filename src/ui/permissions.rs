use super::*;
use crate::platform::{self, AccessAction, AccessReport, Permission};

fn pane_name(permission: Permission, lang: Locale) -> &'static str {
    match permission {
        Permission::Monitor => lang.text("输入监控", "Input Monitoring"),
        Permission::Control if objc2::available!(macos = 27.3) => {
            lang.text("系统与 App 保护覆盖", "System & App Protection Override")
        }
        Permission::Control if objc2::available!(macos = 27.0) => {
            lang.text("设备控制与数据访问", "Device Control and Data Access")
        }
        Permission::Control => lang.text("辅助功能", "Accessibility"),
    }
}

fn permission_row(ui: &mut Ui, lang: Locale, report: &mut AccessReport, permission: Permission) {
    let (allowed, label, detail) = match permission {
        Permission::Control => (
            report.post,
            lang.text("键鼠控制", "Input control"),
            if report.listen.is_some() {
                lang.text(
                    "切换屏幕时控制本机指针和键盘。",
                    "Control the pointer and keyboard when switching screens.",
                )
            } else {
                lang.text(
                    "允许主控机在这台 Mac 上移动指针和输入。",
                    "Let the host move the pointer and type on this Mac.",
                )
            },
        ),
        Permission::Monitor => {
            let Some(allowed) = report.listen else { return };
            (
                allowed,
                lang.text("输入监控", "Input Monitoring"),
                lang.text(
                    "读取本机键鼠操作，以便转发到接收机。",
                    "Read keyboard and mouse input to send it to receivers.",
                ),
            )
        }
    };
    ui.horizontal(|ui| {
        ui.add_sized(
            [145., 32.],
            Label::new(text(label, 15., INK).strong()).halign(Align::Min),
        );
        note(ui, detail);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if allowed {
                ui.label(text(lang.text("●  已开启", "●  Allowed"), 14., SUCCESS));
            } else if action_button(ui, lang.text("去开启", "Set up"), [102., 32.]) {
                report.request(permission);
                ui.ctx().request_repaint();
            }
        });
    });
}

fn guide(ui: &mut Ui, lang: Locale, report: &mut AccessReport) {
    ui.horizontal(|ui| {
        title(ui, lang.text("macOS 权限", "macOS permissions"));
        note(
            ui,
            if report.listen.is_some() {
                lang.text("主控机", "Host")
            } else {
                lang.text("接收机", "Receiver")
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if inline_action(ui, lang.text("重新检查", "Check again")).clicked() {
                *report = platform::access_report(report.listen.is_some());
            }
        });
    });
    permission_row(ui, lang, report, Permission::Control);
    permission_row(ui, lang, report, Permission::Monitor);
    if report.ready() {
        ui.colored_label(
            SUCCESS,
            if report.listen.is_some() {
                lang.text(
                    "权限预检通过，返回主页即可开始共享。",
                    "Checks passed. Go back home to start sharing.",
                )
            } else {
                lang.text(
                    "权限已就绪，返回主页即可连接主控机。",
                    "Ready. Go back home to connect to the host.",
                )
            },
        );
        return;
    }

    let target = match report.action {
        AccessAction::OpenFailed(p) => {
            ui.colored_label(
                RED,
                lang.text(
                    "无法打开系统设置，请按下方路径手动开启。",
                    "Could not open System Settings. Follow the path below.",
                ),
            );
            p
        }
        AccessAction::SettingsOpened(p) => p,
        AccessAction::Idle if !report.post => Permission::Control,
        AccessAction::Idle => Permission::Monitor,
    };
    let pane = pane_name(target, lang);
    note(ui, match lang {
        Locale::Zh => format!("在「系统设置 → 隐私与安全 → {pane}」中允许 MouseAnywhere。切回本窗口会自动复查。"),
        Locale::En => format!("Allow MouseAnywhere in System Settings → Privacy & Security → {pane}. We’ll check again when you return."),
    });
    ui.collapsing(lang.text("找不到应用，或已开启仍未通过？", "App missing or still denied?"), |ui| {
        ui.horizontal_wrapped(|ui| {
            if inline_action(ui, lang.text("在访达中显示", "Show in Finder")).clicked() {
                report.reveal_in_finder();
            }
            ui.label(text(report.app_path().display().to_string(), 13., INK));
        });
        note(ui, lang.text(
            "先退出应用，从「应用程序」重新打开。若有多个副本，请核对上方路径。升级后旧授权失效时，可移除旧条目，再用当前副本申请。",
            "Quit and reopen from Applications. Check the path above if you have several copies. After an update, remove a stale entry and request access from the current copy.",
        ));
    });
}

impl App {
    pub(super) fn permissions(&mut self, ui: &mut Ui) {
        if self.access.is_none() {
            ui.scroll_to_cursor(Some(Align::Min));
        }
        let report = self
            .access
            .get_or_insert_with(|| platform::access_report(self.prefs.host));
        guide(ui, self.locale, report);
        if report.ready()
            && self.session.as_ref().is_some_and(|s| {
                !s.running()
                    && matches!(
                        s.view().status,
                        Message::MacAccess | Message::MacControl | Message::MacMonitor
                    )
            })
        {
            self.session = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_only_offers_missing_permissions_for_the_current_role() {
        let ctx = Context::default();
        theme::apply(&ctx);
        for (post, listen, buttons) in [
            (false, None, 1),
            (true, None, 0),
            (false, Some(false), 2),
            (true, Some(false), 1),
            (false, Some(true), 1),
            (true, Some(true), 0),
        ] {
            let mut report = AccessReport {
                post,
                listen,
                executable: Default::default(),
                action: AccessAction::Idle,
            };
            let output = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 224.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| guide(ui, Locale::En, &mut report));
                },
            );
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let Shape::Text(t) = &shape.shape {
                        Some(t.galley.text())
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(
                labels.iter().filter(|&&label| label == "Set up").count(),
                buttons
            );
            assert_eq!(labels.contains(&"Input Monitoring"), listen.is_some());
            assert_eq!(labels.iter().any(|s| s.contains("back home")), buttons == 0);
        }
    }
}
