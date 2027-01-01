use super::*;

// Discovery can wait indefinitely. An animated spinner repaints the whole window
// every frame, even if there are no new announcements.
fn discovery_status(ui: &mut Ui, message: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
    ui.painter()
        .circle_stroke(rect.center(), 7., Stroke::new(1.5f32, CONNECTION));
    ui.painter().circle_filled(rect.center(), 3., ACCENT);
    note(ui, message);
}

impl App {
    pub(super) fn update_discovery(&mut self, running: bool, view: &View) {
        let host = self.prefs.host;
        let enabled = if host {
            running && self.prefs.discoverable && !matches!(view.status, Message::Starting)
        } else {
            !running && self.manual.is_none()
        };
        if !enabled {
            self.discovery = None;
            return;
        }
        let service = self.discovery.get_or_insert_with(|| {
            Discovery::new(host.then_some((self.prefs.name.trim(), self.prefs.device)))
        });
        if let Ok(service) = service {
            service.refresh(self.prefs.device);
        }
    }

    pub(super) fn sharing_status(&self, ui: &mut Ui, view: &View, running: bool) {
        let lang = self.locale;
        if !self.prefs.discoverable {
            note(
                ui,
                lang.text(
                    "已关闭局域网发现，共享时仍可通过 IP 请求连接。",
                    "Discovery is off. Devices can still request access by IP while sharing.",
                ),
            );
        } else if matches!(self.discovery, Some(Err(_))) {
            ui.colored_label(
                RED,
                lang.text(
                    "局域网发现不可用，请使用手动配对。",
                    "Discovery unavailable. Use manual pairing.",
                ),
            );
        } else if !running {
            note(
                ui,
                lang.text(
                    "共享后，同一局域网的电脑可以发现本机。",
                    "Computers on your network can find you while sharing.",
                ),
            );
        } else if view.peers.len() < 2 {
            ui.horizontal(|ui| {
                discovery_status(
                    ui,
                    lang.text("等待附近的电脑加入…", "Waiting for nearby computers…"),
                );
            });
        } else {
            for peer in view.peers.iter().filter(|p| p.id != LOCAL) {
                ui.horizontal(|ui| {
                    ui.label(text("●", 12., SUCCESS));
                    ui.add(Label::new(&peer.name).truncate());
                });
            }
        }
        ui.add_space(6.);
    }

    pub(super) fn nearby(&mut self, ui: &mut Ui) {
        let lang = self.locale;
        let method_for = |r: &crate::wire::pairing::Record| {
            if self.hub.can_resume(r.ticket) {
                Method::Resume(r.ticket)
            } else {
                Method::Pair(Some(r.device))
            }
        };
        let mut hosts: Vec<_> = self
            .discovery
            .as_ref()
            .and_then(|d| d.as_ref().ok())
            .into_iter()
            .flat_map(|d| d.hosts())
            .map(|h| {
                let saved = self
                    .prefs
                    .pairs
                    .iter()
                    .find(|r| !r.local_host && r.device == h.device);
                (
                    h.name.clone(),
                    h.ip,
                    saved.map_or(Method::Pair(Some(h.device)), method_for),
                    true,
                )
            })
            .collect();
        for r in self.prefs.pairs.iter().filter(|r| !r.local_host) {
            if let IpAddr::V4(ip) = r.ip {
                let method = method_for(r);
                if !hosts.iter().any(|h| h.2 == method) {
                    hosts.push((r.name.clone(), ip, method, false));
                }
            }
        }
        ui.horizontal(|ui| {
            if matches!(self.discovery, Some(Err(_))) {
                ui.colored_label(
                    RED,
                    lang.text("无法搜索，请手动连接", "Discovery unavailable"),
                );
            } else if hosts.iter().all(|h| !h.3) {
                discovery_status(
                    ui,
                    lang.text("正在搜索附近的主控机…", "Searching for hosts…"),
                );
            } else {
                note(ui, lang.text("附近的主控机", "Nearby hosts"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if inline_action(ui, lang.text("刷新", "Refresh")).clicked() {
                    self.discovery = None;
                    ui.ctx().request_repaint();
                }
            });
        });
        for (name, ip, method, nearby) in hosts {
            let saved = matches!(method, Method::Resume(_));
            let needs_pairing = matches!(method, Method::Pair(Some(device)) if self.prefs.pairs.iter().any(|r| !r.local_host && r.device == device));
            let label = if needs_pairing {
                lang.text("重新配对", "Re-pair")
            } else if saved {
                lang.text("连接", "Connect")
            } else {
                lang.text("加入", "Join")
            };
            ui.push_id((ip, name.as_str()), |ui| {
                ui.horizontal(|ui| {
                    let width = ui.available_width() - 82. - ui.spacing().item_spacing.x;
                    ui.allocate_ui(vec2(width, 42.), |ui| {
                        ui.set_min_width(width);
                        ui.vertical(|ui| {
                            ui.add(Label::new(text(&name, 16., INK)).truncate())
                                .on_hover_text(&name);
                            let detail = if !nearby {
                                lang.text("上次地址", "Last address")
                            } else if saved {
                                lang.text("已配对", "Paired")
                            } else {
                                ""
                            };
                            note(ui, format!("{ip}   {detail}"));
                        });
                    });
                    if action_button(ui, label, [82., 32.]) {
                        self.prefs.addr = ip.to_string();
                        self.launch(method);
                    }
                });
            });
        }
    }

    pub(super) fn devices(&mut self, ui: &mut Ui) {
        let lang = self.locale;
        if self.prefs.host {
            if toggle(
                ui,
                &mut self.prefs.discoverable,
                lang.text("允许附近的电脑发现本机", "Allow nearby computers to find me"),
                lang.text(
                    "关闭后停止广播，知道本机 IP 的设备仍可请求验证或使用密钥连接。",
                    "Turning this off stops advertising. Devices with your IP can still request approval or use a key.",
                ),
            ) {
                self.discovery = None;
                self.save_settings();
            }
            divider(ui);
        }
        title(ui, lang.text("已配对设备", "Paired computers"));
        let mut remove = None;
        let mut any = false;
        for r in self
            .prefs
            .pairs
            .iter()
            .filter(|r| r.local_host == self.prefs.host)
        {
            any = true;
            let online = self.hub.online(r.ticket);
            ui.push_id(r.ticket, |ui| {
                ui.horizontal(|ui| {
                    let status = if !self.hub.can_resume(r.ticket) {
                        lang.text("需重新配对", "Pair again")
                    } else if online {
                        lang.text("●  在线", "●  Online")
                    } else {
                        lang.text("●  离线", "●  Offline")
                    };
                    ui.add_sized(
                        [90., 30.],
                        Label::new(text(status, 14., if online { SUCCESS } else { MUTED })),
                    );
                    ui.add_sized([210., 30.], Label::new(&r.name).truncate())
                        .on_hover_text(&r.name);
                    note(ui, r.ip.to_string());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.removing == Some(r.ticket) {
                            if ui
                                .button(text(lang.text("确认移除", "Confirm removal"), 14., RED))
                                .clicked()
                            {
                                remove = Some(r.ticket);
                            }
                            if ui.button(lang.text("取消", "Cancel")).clicked() {
                                self.removing = None;
                            }
                        } else {
                            if inline_action(ui, lang.text("移除", "Remove")).clicked() {
                                self.removing = Some(r.ticket);
                            }
                            if online
                                && inline_action(ui, lang.text("断开", "Disconnect")).clicked()
                            {
                                self.hub.disconnect(r.ticket, false);
                            }
                        }
                    });
                })
            });
        }
        if !any {
            note(
                ui,
                lang.text(
                    "通过验证码配对的电脑会显示在这里。",
                    "Computers paired with a code appear here.",
                ),
            );
        } else {
            note(ui,lang.text("移除会断开连接。下次配对前，请在另一台电脑上也移除此设备。","Removal disconnects the computer. Remove this pairing on the other computer before pairing again."));
        }
        if let Some(ticket) = remove {
            self.hub.disconnect(ticket, true);
            self.removing = None;
            self.save_settings();
        }
    }

    pub(super) fn verification(&mut self, ctx: &Context) {
        let Some(prompt) = self.hub.prompt() else {
            if self.last_prompt.take().is_some() {
                ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                    UserAttentionType::Reset,
                ));
            }
            return;
        };
        if self.last_prompt != Some(prompt.deadline) {
            self.last_prompt = Some(prompt.deadline);
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                UserAttentionType::Informational,
            ));
        }
        let lang = self.locale;
        let host = self.prefs.host;
        let left = prompt
            .deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f32()
            .ceil() as u32;
        let modal = Modal::new(eframe::egui::Id::new(("pair", prompt.deadline)))
            .backdrop_color(BACKDROP)
            .show(ctx, |ui| {
                ui.set_width(360.);
                ui.vertical_centered(|ui| {
                    ui.add_space(12.);
                    title(
                        ui,
                        if host {
                            lang.text("新设备请求加入", "New pairing request")
                        } else {
                            lang.text("确认主控机", "Verify the host")
                        },
                    );
                    ui.add(Label::new(format!("{}  ·  {}", prompt.name, prompt.ip)).truncate());
                    ui.add_space(8.);
                    let digits = format!("{:03} {:03}", prompt.code / 1000, prompt.code % 1000);
                    Frame::new()
                        .fill(HIGHLIGHT)
                        .inner_margin(Margin::symmetric(16, 4))
                        .corner_radius(4)
                        .show(ui, |ui| {
                            ui.label(text(digits, 38., INK).monospace().strong());
                        });
                    ui.add_space(8.);
                    note(
                        ui,
                        if prompt.accepted {
                            lang.text("等待对方确认…", "Waiting for approval…")
                        } else {
                            lang.text(
                                "请核对两台电脑上的验证码，一致后再确认。",
                                "Confirm only if both computers show the same code.",
                            )
                        },
                    );
                    if !host {
                        note(
                            ui,
                            lang.text(
                                "连接后，主控机可以操作本机。",
                                "The host will be able to control this computer.",
                            ),
                        );
                    }
                    note(
                        ui,
                        match lang {
                            Locale::Zh => format!("{left} 秒后失效"),
                            Locale::En => format!("Expires in {left}s"),
                        },
                    );
                });
                ui.add_space(6.);
                ui.columns(2, |cols| {
                    let cancel = if host && !prompt.accepted {
                        lang.text("拒绝", "Decline")
                    } else {
                        lang.text("取消", "Cancel")
                    };
                    if cols[0]
                        .add_sized([cols[0].available_width(), 40.], Button::new(cancel))
                        .clicked()
                    {
                        self.hub.decide(&prompt, false);
                    }
                    let label = if host {
                        lang.text("允许加入", "Allow")
                    } else {
                        lang.text("确认连接", "Connect")
                    };
                    if !prompt.accepted && left > 0 && primary_action(&mut cols[1], label) {
                        self.hub.decide(&prompt, true);
                    }
                });
                ui.add_space(8.);
            });
        if modal.should_close() || left == 0 {
            self.hub.decide(&prompt, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_for_discovery_does_not_animate() {
        let ctx = Context::default();
        theme::apply(&ctx);
        let frame = || {
            ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| discovery_status(ui, "Searching for hosts…"));
                });
            })
        };
        // Let egui settle its initial layout and fonts.
        for _ in 0..3 {
            let _ = frame();
        }
        assert_eq!(
            frame().viewport_output[&ViewportId::ROOT].repaint_delay,
            Duration::MAX
        );
    }
}
