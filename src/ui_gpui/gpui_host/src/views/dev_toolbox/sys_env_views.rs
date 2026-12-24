//! GPUI views for Hosts profile manager, Environment variable profiles + PATH health,
//! cURL local environment selector, and clipboard auto-detect banner.
use super::*;
use crate::i18n::t;
use crate::typography::fpx;
use engine::{clip_detect, curl_env, env_mgr, hosts};
use gpui_kit::{
    component::input::{InputEvent, Textarea, TextareaState},
    Div,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostsAction {
    Load,
    Save,
    Groups,
}

pub(super) struct SysEnvState {
    pub hosts_store: hosts::HostsStore,
    pub selected_host_idx: usize,
    pub hosts_editor: Entity<TextareaState>,
    pub hosts_status: String,
    system_editor: Entity<TextareaState>,
    hosts_original: Option<String>,
    hosts_confirm: Option<HostsAction>,
    hosts_busy: bool,
    hosts_system: bool,

    pub env_store: env_mgr::EnvProfilesStore,
    pub selected_env_idx: usize,
    pub env_editor: Entity<TextareaState>,
    pub env_status: String,
    pub path_entries: Vec<env_mgr::PathEntryInfo>,

    pub curl_envs: curl_env::CurlEnvStore,
    pub curl_env_editor: Entity<TextareaState>,
    pub show_curl_env: bool,

    pub detected_clip: Option<clip_detect::DetectedClipboard>,
}

impl SysEnvState {
    pub fn new(root: &Path, w: &mut Window, cx: &mut Context<Toolbox>) -> Self {
        let system_editor = cx.new(|cx| TextareaState::new(w, cx).rows(16).soft_wrap(false));
        cx.subscribe_in(&system_editor, w, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) && this.sysenv.hosts_confirm.take().is_some() {
                this.sysenv.hosts_status.clear();
                cx.notify();
            }
        })
        .detach();
        let hosts_store = hosts::load_store(root);
        let first_host_entries = hosts_store
            .groups
            .first()
            .map(|g| g.entries.clone())
            .unwrap_or_default();
        let hosts_editor = cx.new(|cx| {
            TextareaState::new(w, cx)
                .default_value(first_host_entries)
                .rows(9)
                .soft_wrap(false)
        });
        cx.subscribe_in(&hosts_editor, w, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                if this.sysenv.hosts_confirm.take().is_some() {
                    this.sysenv.hosts_status.clear();
                    cx.notify();
                }
                let txt = this.sysenv.hosts_editor.read(cx).value().to_string();
                let idx = this.sysenv.selected_host_idx;
                if let Some(g) = this.sysenv.hosts_store.groups.get_mut(idx) {
                    g.entries = txt;
                }
            }
        })
        .detach();

        let env_store = env_mgr::load_store(root);
        let first_env_vars = env_store
            .profiles
            .first()
            .map(|p| p.vars.clone())
            .unwrap_or_default();
        let env_editor = cx.new(|cx| {
            TextareaState::new(w, cx)
                .default_value(first_env_vars)
                .rows(6)
                .soft_wrap(false)
        });
        cx.subscribe_in(&env_editor, w, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let txt = this.sysenv.env_editor.read(cx).value().to_string();
                let idx = this.sysenv.selected_env_idx;
                if let Some(pr) = this.sysenv.env_store.profiles.get_mut(idx) {
                    pr.vars = txt;
                }
            }
        })
        .detach();

        let curl_envs = curl_env::load_store(root);
        let active_curl_vars = curl_envs
            .profiles
            .iter()
            .find(|p| p.id == curl_envs.active_id)
            .or_else(|| curl_envs.profiles.first())
            .map(|p| p.vars.clone())
            .unwrap_or_default();
        let curl_env_editor = cx.new(|cx| {
            TextareaState::new(w, cx)
                .default_value(active_curl_vars)
                .rows(4)
                .soft_wrap(false)
        });
        cx.subscribe_in(&curl_env_editor, w, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let txt = this.sysenv.curl_env_editor.read(cx).value().to_string();
                let aid = this.sysenv.curl_envs.active_id.clone();
                let target_idx = this
                    .sysenv
                    .curl_envs
                    .profiles
                    .iter()
                    .position(|p| p.id == aid)
                    .unwrap_or(0);
                if let Some(p) = this.sysenv.curl_envs.profiles.get_mut(target_idx) {
                    p.vars = txt;
                }
                let _ = curl_env::save_store(&this.root, &this.sysenv.curl_envs);
            }
        })
        .detach();

        Self {
            hosts_store,
            selected_host_idx: 0,
            hosts_editor,
            hosts_status: String::new(),
            system_editor,
            hosts_original: None,
            hosts_confirm: None,
            hosts_busy: false,
            hosts_system: false,
            env_store,
            selected_env_idx: 0,
            env_editor,
            env_status: String::new(),
            path_entries: Vec::new(),
            curl_envs,
            curl_env_editor,
            show_curl_env: false,
            detected_clip: None,
        }
    }
}

impl Toolbox {
    pub(super) fn active_curl_env_vars(&self) -> String {
        if self.sysenv.curl_envs.active_id.is_empty() {
            return String::new();
        }
        self.sysenv
            .curl_envs
            .profiles
            .iter()
            .find(|p| p.id == self.sysenv.curl_envs.active_id)
            .map(|p| p.vars.clone())
            .unwrap_or_default()
    }

    pub(super) fn refresh_path_inspection(&mut self, cx: &mut Context<Self>) {
        self.sysenv.path_entries = env_mgr::inspect_current_paths();
        cx.notify();
    }

    pub(super) fn render_clip_detect_banner(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Option<Div> {
        let det = self.sysenv.detected_clip.as_ref()?;
        if !self.config.allows(det.tool) {
            return None;
        }
        let label = t(det.label_key);
        let det_clone = det.clone();
        Some(
            h_flex()
                .w_full()
                .my(px(6.))
                .px(px(10.))
                .py(px(6.))
                .gap(px(8.))
                .rounded(px(7.))
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.accent_text.opacity(0.35))
                .child(
                    div()
                        .flex_1()
                        .text_size(fpx(crate::typography::TYPE_CAPTION))
                        .text_color(p.text_primary)
                        .child(format!("{}: {}", t("devToolboxBackend.clipDetected"), label)),
                )
                .child(
                    view::button(
                        "clip-det-apply",
                        "sparkles",
                        t("devToolboxBackend.clipApply"),
                        p,
                        true,
                    )
                    .h(px(24.))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.sysenv.detected_clip = None;
                        let target = det_clone.tool;
                        let text = det_clone.text.clone();
                        this.switch(target, w, cx);
                        match target {
                            Tool::Cron => {
                                this.backend
                                    .cron_input
                                    .update(cx, |ed, cx| ed.set_value(&text, w, cx));
                                this.backend.cron_result = engine::cron::analyze_cron(&text);
                            }
                            _ => {
                                // Never auto-send cURL; Source::Paste keeps it as draft.
                                this.submit(Source::Paste(text), w, cx);
                            }
                        }
                        cx.notify();
                    })),
                )
                .child(
                    view::button("clip-det-dismiss", "x", "", p, false)
                        .h(px(24.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sysenv.detected_clip = None;
                            cx.notify();
                        })),
                ),
        )
    }

    pub(super) fn render_curl_env_bar(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let mut bar = v_flex().w_full().gap(px(5.)).pb(px(6.));
        let mut row = h_flex().w_full().flex_wrap().gap(px(5.)).child(
            view::button(
                "curl-env-none",
                "",
                t("devToolboxBackend.envOff"),
                p,
                self.sysenv.curl_envs.active_id.is_empty(),
            )
            .h(px(24.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sysenv.curl_envs.active_id.clear();
                let _ = curl_env::save_store(&this.root, &this.sysenv.curl_envs);
                cx.notify();
            })),
        );
        for (ix, pr) in self.sysenv.curl_envs.profiles.iter().enumerate() {
            let pid = pr.id.clone();
            let pvars = pr.vars.clone();
            let active = self.sysenv.curl_envs.active_id == pr.id;
            row = row.child(
                view::button(("curl-env", ix), "", pr.name.clone(), p, active)
                    .h(px(24.))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.sysenv.curl_envs.active_id = pid.clone();
                        this.sysenv
                            .curl_env_editor
                            .update(cx, |ed, cx| ed.set_value(&pvars, w, cx));
                        let _ = curl_env::save_store(&this.root, &this.sysenv.curl_envs);
                        cx.notify();
                    })),
            );
        }
        row = row.child(
            view::button(
                "curl-env-edit",
                "settings",
                t("devToolboxBackend.editEnvVars"),
                p,
                self.sysenv.show_curl_env,
            )
            .h(px(24.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sysenv.show_curl_env = !this.sysenv.show_curl_env;
                cx.notify();
            })),
        );
        bar = bar.child(row);
        if self.sysenv.show_curl_env {
            bar = bar.child(
                div()
                    .w_full()
                    .h(px(76.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(p.border_subtle)
                    .bg(p.surface_bg)
                    .overflow_hidden()
                    .child(Textarea::new(&self.sysenv.curl_env_editor)),
            );
        }
        bar
    }

    fn hosts_action(&mut self, action: HostsAction, w: &mut Window, cx: &mut Context<Self>) {
        if self.sysenv.hosts_busy {
            return;
        }
        let original = self.sysenv.hosts_original.clone();
        let text = self.sysenv.system_editor.read(cx).value().to_string();
        let dirty = original
            .as_ref()
            .is_some_and(|s| hosts::editor_text(s) != text);
        if action == HostsAction::Groups && dirty {
            self.sysenv.hosts_status = tr("请先保存或放弃系统 Hosts 修改").to_string();
            cx.notify();
            return;
        }
        if (action != HostsAction::Load || dirty) && self.sysenv.hosts_confirm != Some(action) {
            self.sysenv.hosts_confirm = Some(action);
            self.sysenv.hosts_status = if action == HostsAction::Load {
                tr("确认放弃修改")
            } else {
                tr("保存前请检查内容，系统将保留原文件备份")
            }
            .to_string();
            cx.notify();
            return;
        }
        self.sysenv.hosts_confirm = None;
        let groups = self.sysenv.hosts_store.clone();
        if action == HostsAction::Groups {
            if let Err(e) = hosts::save_store(&self.root, &groups) {
                self.sysenv.hosts_status = e;
                cx.notify();
                return;
            }
        }
        self.sysenv.hosts_busy = true;
        self.sysenv.hosts_status = tr("处理中…").to_string();
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match action {
                        HostsAction::Load => hosts::read_system().map(|s| (s, String::new())),
                        HostsAction::Save => match original {
                            Some(s) => hosts::save_system(&s, &text),
                            None => Err(tr("保存失败或已取消").to_string()),
                        },
                        HostsAction::Groups => hosts::apply_to_system_hosts(&groups.groups),
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.sysenv.hosts_busy = false;
                match result {
                    Ok((raw, status)) => {
                        let value = hosts::editor_text(&raw);
                        this.sysenv.hosts_original = Some(raw);
                        this.sysenv
                            .system_editor
                            .update(cx, |ed, cx| ed.set_value(value, w, cx));
                        this.sysenv.hosts_status = status;
                    }
                    Err(e) => this.sysenv.hosts_status = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn system_hosts_page(&self, mut root: Div, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let mut bar = h_flex().w_full().flex_wrap().gap(px(6.)).child(
            view::button("hosts-load", "refresh-cw", tr("重新载入"), p, false).on_click(
                cx.listener(|this, _, w, cx| this.hosts_action(HostsAction::Load, w, cx)),
            ),
        );
        if self.sysenv.hosts_original.is_some() {
            bar = bar.child(
                view::button("hosts-save", "save", tr("保存"), p, true).on_click(
                    cx.listener(|this, _, w, cx| this.hosts_action(HostsAction::Save, w, cx)),
                ),
            );
        }
        root = root.child(bar).child(
            div()
                .text_color(p.text_muted)
                .child(hosts::system_hosts_path().display().to_string()),
        );
        if self.sysenv.hosts_original.is_some() {
            root = root.child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.border_subtle)
                    .bg(p.surface_bg)
                    .overflow_hidden()
                    .child(Textarea::new(&self.sysenv.system_editor)),
            );
        }
        root.child(
            div()
                .text_color(p.text_secondary)
                .child(self.sysenv.hosts_status.clone()),
        )
    }

    pub(super) fn render_hosts_tool(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let mut root = v_flex().w_full().flex_1().min_h_0().gap(px(8.)).py(px(10.));
        let mut tabs = h_flex().w_full().flex_wrap().gap(px(6.));
        if self.sysenv.hosts_busy {
            return root.child(self.sysenv.hosts_status.clone());
        }
        tabs = tabs.child(
            view::button(
                "host-system",
                "file-code-2",
                tr("系统 Hosts"),
                p,
                self.sysenv.hosts_system,
            )
            .on_click(cx.listener(|this, _, w, cx| {
                this.sysenv.hosts_system = true;
                this.sysenv.hosts_confirm = None;
                this.sysenv.hosts_status.clear();
                if this.sysenv.hosts_original.is_none() {
                    this.hosts_action(HostsAction::Load, w, cx)
                }
                cx.notify();
            })),
        );
        for (ix, g) in self.sysenv.hosts_store.groups.iter().enumerate() {
            let selected = !self.sysenv.hosts_system && ix == self.sysenv.selected_host_idx;
            let label = format!("{} {}", if g.enabled { "[ON]" } else { "[OFF]" }, g.name);
            tabs = tabs.child(
                view::button(("host-grp", ix), "", label, p, selected).on_click(cx.listener(
                    move |this, _, w, cx| {
                        this.sysenv.hosts_system = false;
                        this.sysenv.hosts_confirm = None;
                        this.sysenv.hosts_status.clear();
                        this.sysenv.selected_host_idx = ix;
                        if let Some(grp) = this.sysenv.hosts_store.groups.get(ix) {
                            let val = grp.entries.clone();
                            this.sysenv
                                .hosts_editor
                                .update(cx, |ed, cx| ed.set_value(&val, w, cx));
                        }
                        cx.notify();
                    },
                )),
            );
        }
        root = root.child(tabs);
        if let Some(action) = self.sysenv.hosts_confirm {
            let label = if action == HostsAction::Load {
                tr("确认放弃修改")
            } else {
                tr("确认覆盖并备份")
            };
            root = root.child(
                h_flex()
                    .gap(px(6.))
                    .child(
                        view::button("host-confirm", "check", label, p, true).on_click(
                            cx.listener(move |this, _, w, cx| this.hosts_action(action, w, cx)),
                        ),
                    )
                    .child(
                        view::button("host-cancel", "x", tr("取消"), p, false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.sysenv.hosts_confirm = None;
                                this.sysenv.hosts_status.clear();
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }
        if self.sysenv.hosts_system {
            return self.system_hosts_page(root, p, cx);
        }

        let enabled = self
            .sysenv
            .hosts_store
            .groups
            .get(self.sysenv.selected_host_idx)
            .is_some_and(|g| g.enabled);
        root = root.child(
            h_flex()
                .gap(px(6.))
                .child(
                    view::button(
                        "host-toggle",
                        if enabled { "check" } else { "power" },
                        if enabled {
                            t("devToolboxBackend.disableGroup")
                        } else {
                            t("devToolboxBackend.enableGroup")
                        },
                        p,
                        enabled,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sysenv.hosts_confirm = None;
                        this.sysenv.hosts_status.clear();
                        let idx = this.sysenv.selected_host_idx;
                        if let Some(g) = this.sysenv.hosts_store.groups.get_mut(idx) {
                            g.enabled = !g.enabled;
                        }
                        let _ = hosts::save_store(&this.root, &this.sysenv.hosts_store);
                        cx.notify();
                    })),
                )
                .child(
                    view::button(
                        "host-apply",
                        "play",
                        t("devToolboxBackend.applyHosts"),
                        p,
                        true,
                    )
                    .on_click(
                        cx.listener(|this, _, w, cx| this.hosts_action(HostsAction::Groups, w, cx)),
                    ),
                )
                .child(
                    view::button(
                        "host-copy-block",
                        "copy",
                        t("devToolboxBackend.copyHostsBlock"),
                        p,
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        let blk = hosts::build_managed_block(&this.sysenv.hosts_store.groups);
                        cx.write_to_clipboard(ClipboardItem::new_string(blk));
                        this.sysenv.hosts_status = tr("已复制").to_string();
                        cx.notify();
                    })),
                ),
        );

        root = root.child(
            div()
                .w_full()
                .flex_1()
                .min_h_0()
                .rounded(px(8.))
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.surface_bg)
                .overflow_hidden()
                .child(Textarea::new(&self.sysenv.hosts_editor)),
        );
        if !self.sysenv.hosts_status.is_empty() {
            root = root.child(
                div()
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .text_color(p.text_muted)
                    .child(self.sysenv.hosts_status.clone()),
            );
        }
        root
    }

    pub(super) fn render_env_tool(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let mut root = v_flex().w_full().flex_1().min_h_0().gap(px(8.)).py(px(10.));
        let mut tabs = h_flex().w_full().flex_wrap().gap(px(6.));
        for (ix, pr) in self.sysenv.env_store.profiles.iter().enumerate() {
            let sel = ix == self.sysenv.selected_env_idx;
            tabs = tabs.child(
                view::button(("env-prof", ix), "", pr.name.clone(), p, sel).on_click(cx.listener(
                    move |this, _, w, cx| {
                        this.sysenv.selected_env_idx = ix;
                        if let Some(p) = this.sysenv.env_store.profiles.get(ix) {
                            let val = p.vars.clone();
                            this.sysenv
                                .env_editor
                                .update(cx, |ed, cx| ed.set_value(&val, w, cx));
                        }
                        cx.notify();
                    },
                )),
            );
        }
        root = root.child(tabs);

        root = root.child(
            h_flex()
                .gap(px(6.))
                .child(
                    view::button(
                        "env-apply",
                        "play",
                        t("devToolboxBackend.applyEnvProfile"),
                        p,
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = env_mgr::save_store(&this.root, &this.sysenv.env_store);
                        if let Some(pr) = this.sysenv.env_store.profiles.get(this.sysenv.selected_env_idx) {
                            match env_mgr::apply_profile(pr) {
                                Ok(n) => {
                                    this.sysenv.env_status = format!("Applied {n} HKCU variable(s) & broadcast WM_SETTINGCHANGE");
                                    this.sysenv.env_store.active_id = pr.id.clone();
                                    let _ = env_mgr::save_store(&this.root, &this.sysenv.env_store);
                                }
                                Err(e) => this.sysenv.env_status = e,
                            }
                        }
                        cx.notify();
                    })),
                )
                .child(
                    view::button(
                        "env-scan-path",
                        "search",
                        t("devToolboxBackend.scanPath"),
                        p,
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_path_inspection(cx);
                    })),
                )
                .child(
                    view::button(
                        "env-clean-path",
                        "trash-2",
                        t("devToolboxBackend.cleanUserPath"),
                        p,
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        match env_mgr::cleanup_current_user_path() {
                            Ok(n) => {
                                this.sysenv.env_status = format!("Removed {n} invalid/duplicate user PATH entries");
                                this.refresh_path_inspection(cx);
                            }
                            Err(e) => this.sysenv.env_status = e,
                        }
                        cx.notify();
                    })),
                ),
        );

        root = root.child(
            div()
                .w_full()
                .h(px(110.))
                .rounded(px(8.))
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.surface_bg)
                .overflow_hidden()
                .child(Textarea::new(&self.sysenv.env_editor)),
        );

        if !self.sysenv.env_status.is_empty() {
            root = root.child(
                div()
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .text_color(p.accent_text)
                    .child(self.sysenv.env_status.clone()),
            );
        }

        let mut list = v_flex()
            .id("path-health-list")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(8.))
            .gap(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_bg);
        for item in &self.sysenv.path_entries {
            let (tag, color) = match item.status {
                env_mgr::PathStatus::Valid => ("OK", p.success),
                env_mgr::PathStatus::Missing => ("MISSING", p.danger),
                env_mgr::PathStatus::Duplicate => ("DUP", p.danger),
            };
            let scope = if item.is_user { "USER" } else { "SYS" };
            list = list.child(
                h_flex()
                    .gap(px(8.))
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .child(div().w(px(36.)).text_color(p.text_muted).child(scope))
                    .child(div().w(px(58.)).text_color(color).child(tag))
                    .child(div().flex_1().min_w_0().text_color(p.text_primary).child(item.raw.clone())),
            );
        }
        root.child(list)
    }
}
