//! LAN / OpenVPN real-time clipboard sync with Android companion app.
//! Secrets and pairing codes never flow through generic settings caches.
use super::*;
use gpui_kit::component::input::InputState;
use gpui_kit::AppContext;
use qrcode::{Color as QrColor, QrCode};

const DRAFT: &str = "_lan_sync_draft";
const PAIR: &str = "_lan_sync_pair";
const PORT: &str = "lan-sync-port";
const SAVING: &str = "_lan_sync_saving";

fn label(key: &str) -> String {
    i18n::t_str(&format!("lanSync.{key}"))
}

fn build_draft(value: &Value) -> Option<Value> {
    let src = value.get("settings").unwrap_or(value);
    if value["ok"] == false || !src["enabled"].is_boolean() {
        return None;
    }
    Some(json!({
        "enabled": src["enabled"].as_bool().unwrap_or(false),
        "autoCopy": src["autoCopy"].as_bool().unwrap_or(true),
        "showDevice": src["showDevice"].as_bool().unwrap_or(true),
        "port": src["port"].as_u64().unwrap_or(18300),
        "status": src["status"].as_str().unwrap_or("off"),
        "onlineCount": src["onlineCount"].as_u64().unwrap_or(0),
        "hosts": src["hosts"].clone(),
        "devices": src["devices"].clone(),
    }))
}

fn render_qr_matrix(qr_text: &str) -> Option<Div> {
    let code = QrCode::new(qr_text.as_bytes()).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let cell = px(4.0);
    let mut grid = v_flex()
        .bg(gpui_kit::white())
        .p(px(10.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(gpui_kit::rgba(0x00000018));

    for y in 0..width {
        let mut row = h_flex();
        let row_offset = y * width;
        for x in 0..width {
            let dark = colors[row_offset + x] == QrColor::Dark;
            row = row.child(
                div()
                    .w(cell)
                    .h(cell)
                    .bg(if dark { gpui_kit::black() } else { gpui_kit::white() }),
            );
        }
        grid = grid.child(row);
    }
    Some(grid)
}

impl SettingsAppView {
    pub(in crate::views::settings_view) fn handle_lan_sync(
        &mut self,
        tag: &str,
        result: Value,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if tag == "_lan_send_file" {
            if result["cancelled"] == true {
                return;
            }
            if result["ok"] == true {
                let msg_key = if result["queued"] == true {
                    "queuedOffline"
                } else {
                    "fileOffered"
                };
                self.toast_text = Some((label(msg_key), false));
            } else if result["error"].as_str() == Some("no_online_device") {
                self.toast_text = Some((label("noOnlineDevice"), true));
            } else {
                self.toast_text = Some((label("fileOfferFailed"), true));
            }
            cx.notify();
            return;
        }
        if tag == "_lan_open_dir" {
            return;
        }
        if tag == "_lan_pair" {
            if result["ok"] == true && result["qrText"].is_string() {
                self.domains.insert(PAIR.to_string(), result);
            } else {
                self.toast_text = Some((label("pairFailed"), true));
            }
            cx.notify();
            return;
        }
        let saved = tag == "_lan_saved";
        if saved {
            self.ui_flags.remove(SAVING);
        }
        if self.active_page != "backup" {
            return;
        }
        let Some(form) = build_draft(&result) else {
            self.toast_text = Some((label("failed"), true));
            self.ui_flags.remove("_lan_loading");
            return;
        };
        self.ui_flags.remove("_lan_loading");
        if saved {
            self.toast_text = Some((label("saved"), false));
            self.domains.remove(PAIR);
        }
        self.domains.insert(DRAFT.to_string(), form);
        self.text_inputs.remove(PORT);
        cx.notify();
    }

    fn save_lan_sync(&mut self, cx: &mut Context<Self>) {
        if !is_ipc_connected() || self.ui_flags.contains_key(SAVING) {
            return;
        }
        let Some(draft) = self.domains.get(DRAFT) else {
            return;
        };
        let port = self
            .text_inputs
            .get(PORT)
            .and_then(|i| i.read(cx).value().trim().parse::<u64>().ok())
            .unwrap_or_else(|| draft["port"].as_u64().unwrap_or(18300))
            .clamp(1024, 65535);
        let body = json!({
            "enabled": draft["enabled"].as_bool().unwrap_or(false),
            "autoCopy": draft["autoCopy"].as_bool().unwrap_or(true),
            "showDevice": draft["showDevice"].as_bool().unwrap_or(true),
            "port": port,
        });
        self.ui_flags.insert(SAVING.to_string(), true);
        self.fetch_rpc_into("_lan_saved", "clipboard.setLanSync", body, cx);
        cx.notify();
    }

    pub(super) fn render_lan_sync_card(
        &mut self,
        pal: GpuiPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut card = elevated_card(pal).p(px(16.0)).gap(px(12.0));
        let title = h_dir()
            .items_center()
            .gap(px(8.0))
            .child(lucide_svg("link", 16.0).text_color(pal.text_secondary))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label("title")),
            );

        let Some(draft) = self.domains.get(DRAFT).cloned() else {
            if is_ipc_connected() && !self.ui_flags.contains_key("_lan_requested") {
                self.ui_flags.insert("_lan_requested".into(), true);
                self.ui_flags.insert("_lan_loading".into(), true);
                self.fetch_rpc_into("_lan_init", "clipboard.getLanSync", json!({}), cx);
            }
            return card.child(title).child(
                std_button(
                    "lan-load",
                    if self.ui_flags.contains_key("_lan_loading") {
                        i18n::t_str("common.loading")
                    } else {
                        i18n::t_str("common.refresh")
                    },
                    BTN_H_COMPACT,
                )
                .disabled(!is_ipc_connected() || self.ui_flags.contains_key("_lan_loading"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui_flags.remove("_lan_requested");
                    cx.notify();
                })),
            );
        };

        let enabled = draft["enabled"] == true;
        let saving = self.ui_flags.contains_key(SAVING);
        let online_count = draft["onlineCount"].as_u64().unwrap_or(0);
        let (status_key, status_color) = match draft["status"].as_str().unwrap_or("off") {
            "listening" => ("listening", pal.success),
            "starting" => ("waiting", pal.warning),
            "off" => ("off", pal.text_muted),
            _ => ("error", pal.danger),
        };

        if saving {
            return card.child(title).child(i18n::t("common.loading"));
        }

        card = card
            .child(
                h_dir()
                    .w_full()
                    .items_center()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(8.0))
                    .child(title)
                    .child(
                        h_dir()
                            .items_center()
                            .gap(px(8.0))
                            .child(status_pill(status_color, label(status_key), pal))
                            .child(Switch::new("lan-enable").checked(enabled).on_change(
                                cx.listener(|this, checked: &bool, _, cx| {
                                    if let Some(d) = this.domains.get_mut(DRAFT) {
                                        d["enabled"] = json!(*checked);
                                    }
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .child(div().text_color(pal.text_muted).child(label("hint")));

        if enabled {
            let port_input = self
                .text_inputs
                .entry(PORT.into())
                .or_insert_with(|| {
                    cx.new(|cx| {
                        let mut s = InputState::new(window, cx).placeholder("18300");
                        s.set_value(
                            draft["port"].as_u64().unwrap_or(18300).to_string(),
                            window,
                            cx,
                        );
                        s
                    })
                })
                .clone();

            let hosts_text = draft["hosts"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("  ·  ")
                })
                .unwrap_or_default();

            let auto_copy = draft["autoCopy"] == true;
            let show_device = draft["showDevice"] == true;

            card = card
                .child(
                    h_dir()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(div().text_color(pal.text_secondary).child(label("port")))
                        .child(div().w(px(110.0)).child(t3k_input(&port_input, BTN_H_COMPACT)))
                        .child(
                            selectable_chip("lan-auto-copy", label("autoCopy"), auto_copy, pal)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(d) = this.domains.get_mut(DRAFT) {
                                        d["autoCopy"] = json!(!auto_copy);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            selectable_chip("lan-show-device", label("showDevice"), show_device, pal)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(d) = this.domains.get_mut(DRAFT) {
                                        d["showDevice"] = json!(!show_device);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(crate::typography::fpx(crate::typography::TYPE_CAPTION))
                        .text_color(pal.text_muted)
                        .child(format!(
                            "{}: {}   |   {}: {}",
                            label("hosts"),
                            if hosts_text.is_empty() { "-" } else { &hosts_text },
                            label("onlineCount"),
                            online_count
                        )),
                );

            if let Some(pair) = self.domains.get(PAIR).cloned() {
                let qr_text = pair["qrText"].as_str().unwrap_or_default();
                let pair_code = pair["pairCode"].as_str().unwrap_or_default();
                let mut pair_box = h_dir()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(px(14.0))
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(pal.surface_bg)
                    .border_1()
                    .border_color(pal.border_hairline);
                if let Some(matrix) = render_qr_matrix(qr_text) {
                    pair_box = pair_box.child(matrix);
                }
                pair_box = pair_box.child(
                    v_flex()
                        .gap(px(6.0))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(label("pairTitle")),
                        )
                        .child(
                            div()
                                .text_color(pal.text_secondary)
                                .child(label("pairHint")),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(pal.accent)
                                .child(format!("{}: {}", label("pairCode"), pair_code)),
                        ),
                );
                card = card.child(pair_box);
            }

            if let Some(devices) = draft["devices"].as_array() {
                if !devices.is_empty() {
                    let mut list = v_flex().gap(px(6.0));
                    for dev in devices {
                        let id = dev["deviceId"].as_str().unwrap_or_default().to_string();
                        let name = dev["name"].as_str().unwrap_or("Android").to_string();
                        let online = dev["online"] == true;
                        let remove_id = id.clone();
                        list = list.child(
                            h_dir()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(8.0))
                                .bg(pal.surface_bg)
                                .child(
                                    h_dir()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(status_pill(
                                            if online { pal.success } else { pal.text_muted },
                                            label(if online { "online" } else { "offline" }),
                                            pal,
                                        ))
                                        .child(div().text_color(pal.text_primary).child(name)),
                                )
                                .child(
                                    std_button(
                                        SharedString::from(format!("lan-rm-{id}")),
                                        label("unbind"),
                                        BTN_H_COMPACT,
                                    )
                                    .outline()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.fetch_rpc_into(
                                            "_lan_saved",
                                            "clipboard.removeLanDevice",
                                            json!({ "deviceId": remove_id }),
                                            cx,
                                        );
                                    })),
                                ),
                        );
                    }
                    card = card.child(list);
                }
            }
        }

        card.child(
            h_dir()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    std_button("lan-save", i18n::t("common.save"), BTN_H_COMPACT)
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| this.save_lan_sync(cx))),
                )
                .child(
                    std_button("lan-refresh", i18n::t("common.refresh"), BTN_H_COMPACT)
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fetch_rpc_into("_lan_init", "clipboard.getLanSync", json!({}), cx);
                        })),
                )
                .when(enabled, |this| {
                    this.child(
                        std_button("lan-pair-btn", label("showPairQr"), BTN_H_COMPACT)
                            .outline()
                            .icon(t3k_btn_icon("code-2"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fetch_rpc_into(
                                    "_lan_pair",
                                    "clipboard.createLanPair",
                                    json!({}),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        std_button("lan-send-file", label("sendFile"), BTN_H_COMPACT)
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fetch_rpc_into(
                                    "_lan_send_file",
                                    "clipboard.lanSendFile",
                                    json!({}),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        std_button("lan-open-dir", label("openReceivedDir"), BTN_H_COMPACT)
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fetch_rpc_into(
                                    "_lan_open_dir",
                                    "clipboard.lanOpenReceivedDir",
                                    json!({}),
                                    cx,
                                );
                            })),
                    )
                }),
        )
    }
}
