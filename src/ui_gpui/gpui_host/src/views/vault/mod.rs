//! Password manager. Only public metadata comes back from the private host pipe.
mod browse;
mod forms;
use crate::{
    assets_icons::lucide_svg, i18n::tr_zh as tr, theme_bridge::GpuiPalette,
    typography::{TYPE_BODY, TYPE_CAPTION, fpx},
    ui_primitives::t3k_input,
};
use gpui_kit::component::{
    TitleBar, h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, px,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    io::{BufRead, Write},
    sync::mpsc,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: usize,
    name: String,
    category: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    has_totp: bool,
    pinned: bool,
    hidden: bool,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TotpEntry {
    id: usize,
    code: String,
    remaining_secs: u64,
    #[allow(dead_code)]
    period: u64,
}
#[derive(Clone, PartialEq, Eq)]
enum Filter {
    All,
    Pinned,
    Hidden,
    Uncategorized,
    Category(String),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Browse,
    Edit,
    Archive,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Reply {
    ok: bool,
    message: String,
    rows: Option<Vec<Row>>,
    codes: Option<Vec<TotpEntry>>,
    transfer: bool,
    unlocked: bool,
    close: bool,
    folder: Option<String>,
    backup_enabled: Option<bool>,
    prompt: String,
}

struct Vault {
    title: String,
    dark: bool,
    accent: String,
    hwnd: usize,
    focus: gpui_kit::FocusHandle,
    rows: Vec<Row>,
    totp_codes: HashMap<usize, TotpEntry>,
    selected: BTreeSet<usize>,
    filter: Filter,
    anchor: Option<usize>,
    scroll: UniformListScrollHandle,
    search: Entity<InputState>,
    name: Entity<InputState>,
    category: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    totp: Entity<InputState>,
    clear_totp: bool,
    folder: Entity<InputState>,
    master: Entity<InputState>,
    confirm: Entity<InputState>,
    page: Page,
    editing: Option<usize>,
    transfer: bool,
    unlocked: bool,
    backup_enabled: bool,
    busy: bool,
    initialized: bool,
    pending: Option<&'static str>,
    prompt: Option<(&'static str, String)>,
    notice: String,
    failed: bool,
    tx: mpsc::Sender<Zeroizing<Vec<u8>>>,
    rx: mpsc::Receiver<Reply>,
    poll: Instant,
    totp_poll: Instant,
}
fn secret_input(w: &mut Window, cx: &mut Context<Vault>) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).masked(true).context_menu(false))
}
fn start_io() -> (mpsc::Sender<Zeroizing<Vec<u8>>>, mpsc::Receiver<Reply>) {
    let (tx, output) = mpsc::channel::<Zeroizing<Vec<u8>>>();
    let (input, rx) = mpsc::channel::<Reply>();
    std::thread::spawn(move || {
        let mut pipe = std::io::stdout().lock();
        for bytes in output {
            if pipe.write_all(&bytes).and_then(|_| pipe.flush()).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let Ok(reply) = serde_json::from_str::<Reply>(&line) else {
                break;
            };
            if input.send(reply).is_err() {
                break;
            }
        }
    });
    (tx, rx)
}
pub fn open(dark: bool, accent: String, cx: &mut App) {
    crate::set_current_surface_material(crate::SurfaceMaterial::Solid);
    let title = format!("Tools3000 · {}", tr("密码库"));
    let opts = crate::window_shell::build_app_window_options(&title, 960., 680., 800., 560., cx);
    cx.on_window_closed(|cx, _| cx.quit()).detach();
    let key = title.clone();
    let task = gpui_kit::open_window(opts, cx, move |w, cx| {
        crate::apply_gpui_theme(dark, &accent, Some(w), cx);
        cx.new(|cx| Vault::new(key, dark, accent, w, cx))
    });
    cx.spawn(async move |cx| {
        if task.await.is_err() {
            let _ = cx.update(|cx| cx.quit());
            return;
        }
        crate::window_shell::sync_own_window_backdrop_by_title(
            &title,
            dark,
            crate::SurfaceMaterial::Solid,
        );
        crate::window_shell::reveal_and_focus_own_window(&title);
    })
    .detach();
}
impl Vault {
    fn new(
        title: String,
        dark: bool,
        accent: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = start_io();
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(tr("搜索描述、账号或分类")));
        cx.subscribe_in(&search, w, |this, _, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::Change) {
                this.search_changed(cx)
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let handle = w.window_handle();
        let me = cx.weak_entity();
        cx.intercept_keystrokes(move |event, w, cx| {
            if w.window_handle() != handle {
                return;
            }
            let k = &event.keystroke;
            if k.modifiers.control
                && matches!(k.key.as_str(), "z" | "y" | "x" | "c" | "insert")
                && me
                    .read_with(cx, |v, cx| {
                        [&v.password, &v.totp, &v.master, &v.confirm]
                            .iter()
                            .any(|s| s.read(cx).focus_handle(cx).is_focused(w))
                    })
                    .unwrap_or(false)
            {
                cx.stop_propagation();
                w.prevent_default();
            }
        })
        .detach();
        cx.spawn_in(w, async move |this, cx| {
            loop {
                let Ok(wait) = this.update_in(cx, |v, w, cx| v.tick(w, cx)) else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(wait))
                    .await;
            }
        })
        .detach();
        Self {
            title,
            dark,
            accent,
            focus,
            hwnd: 0,
            tx,
            rx,
            rows: vec![],
            totp_codes: HashMap::new(),
            selected: BTreeSet::new(),
            anchor: None,
            filter: Filter::All,
            scroll: UniformListScrollHandle::new(),
            search,
            name: cx.new(|cx| InputState::new(w, cx).placeholder(tr("例如：工作邮箱"))),
            category: cx
                .new(|cx| InputState::new(w, cx).placeholder(tr("输入新分类，或选择已有分类"))),
            username: cx
                .new(|cx| InputState::new(w, cx).placeholder(tr("例如：name@example.com（可选）"))),
            folder: cx.new(|cx| InputState::new(w, cx).placeholder(tr("选择本地目录或同步目录"))),
            password: secret_input(w, cx),
            totp: secret_input(w, cx),
            clear_totp: false,
            master: secret_input(w, cx),
            confirm: secret_input(w, cx),
            busy: true,
            initialized: false,
            pending: None,
            prompt: None,
            transfer: false,
            editing: None,
            unlocked: false,
            backup_enabled: false,
            failed: false,
            notice: String::new(),
            page: Page::Browse,
            poll: Instant::now(),
            totp_poll: Instant::now() - Duration::from_secs(10),
        }
    }
    fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) -> u64 {
        match self.rx.try_recv() {
            Ok(reply) => self.receive(reply, w, cx),
            Err(mpsc::TryRecvError::Disconnected) => {
                cx.quit();
                return 1000;
            }
            _ => {}
        }
        if self.pending.is_none() {
            if self.hwnd == 0 {
                if let Some(h) = crate::window_shell::find_own_window_by_title(&self.title) {
                    self.hwnd = h.0 as usize;
                    self.send("init", json!({}), cx);
                } else if self.poll.elapsed() > Duration::from_secs(8) {
                    cx.quit();
                }
            } else if self.initialized
                && self.unlocked
                && self.page == Page::Browse
                && self.rows.iter().any(|r| r.has_totp)
                && self.totp_poll.elapsed() >= Duration::from_secs(1)
            {
                self.totp_poll = Instant::now();
                self.send("totpCodes", json!({}), cx);
            } else if self.initialized
                && self.unlocked
                && self.poll.elapsed() > Duration::from_secs(10)
            {
                self.send("status", json!({}), cx);
            }
        }
        if self.pending.is_some() || self.hwnd == 0 {
            32
        } else {
            180
        }
    }
    fn send(&mut self, op: &'static str, mut req: Value, cx: &mut Context<Self>) {
        req["op"] = json!(op);
        req["hwnd"] = json!(self.hwnd);
        let mut bytes = Zeroizing::new(serde_json::to_vec(&req).unwrap_or_default());
        for k in ["password", "totp", "master", "confirm"] {
            if let Some(Value::String(s)) = req.get_mut(k) {
                s.zeroize()
            }
        }
        bytes.push(b'\n');
        if self.tx.send(bytes).is_err() {
            cx.quit();
            return;
        }
        self.pending = Some(op);
        self.poll = Instant::now();
        self.busy = !matches!(op, "status" | "totpCodes");
        if self.busy {
            self.notice.clear();
            self.failed = false;
            cx.notify()
        }
    }
    fn wipe(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.password = secret_input(w, cx);
        self.totp = secret_input(w, cx);
        self.master = secret_input(w, cx);
        self.confirm = secret_input(w, cx);
    }
    fn reset_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_value("", w, cx));
        self.filter = Filter::All;
        self.selected.clear();
        self.anchor = None;
    }
    fn receive(&mut self, reply: Reply, w: &mut Window, cx: &mut Context<Self>) {
        let Some(op) = self.pending.take() else {
            return;
        };
        self.busy = false;
        let was_unlocked = self.unlocked;
        self.unlocked = reply.unlocked;
        if op == "status" {
            if was_unlocked && !self.unlocked {
                self.wipe(w, cx);
                self.totp_codes.clear();
                self.prompt = None;
                if self.page == Page::Archive {
                    self.page = Page::Browse
                }
                self.notice = "密码库已锁定。".into();
                cx.notify();
            }
            return;
        }
        if op == "totpCodes" {
            if !self.unlocked {
                self.totp_codes.clear();
            } else if let Some(codes) = reply.codes {
                self.totp_codes = codes.into_iter().map(|c| (c.id, c)).collect();
            }
            cx.notify();
            return;
        }
        if !self.unlocked {
            self.totp_codes.clear();
        } else if !was_unlocked {
            self.totp_poll = Instant::now() - Duration::from_secs(10);
        }
        if reply.close {
            cx.quit();
            return;
        }
        self.failed = !reply.ok;
        self.notice = reply.message;
        if let Some(rows) = reply.rows {
            self.rows = rows;
            self.selected.clear();
            self.anchor = None;
        }
        if let Some(dir) = reply.folder {
            self.folder.update(cx, |s, cx| s.set_value(dir, w, cx));
        }
        if let Some(on) = reply.backup_enabled {
            self.backup_enabled = on;
        }
        if !reply.ok {
            cx.notify();
            return;
        }
        match op {
            "init" => {
                self.initialized = true;
                self.transfer = reply.transfer;
                if self.transfer {
                    self.start_edit(None, w, cx)
                } else {
                    self.search.update(cx, |s, cx| s.focus(w, cx));
                }
            }
            "edit" => self.start_edit(self.editing, w, cx),
            "archive" => {
                self.page = Page::Archive;
                self.wipe(w, cx);
                self.focus.focus(w, cx)
            }
            "import" | "restore" if !reply.prompt.is_empty() => {
                self.prompt = Some((
                    if op == "import" {
                        "importConfirm"
                    } else {
                        "restoreConfirm"
                    },
                    reply.prompt,
                ));
                self.focus.focus(w, cx)
            }
            "save" | "importConfirm" | "restoreConfirm" => {
                let follow = matches!(self.filter, Filter::Category(_) | Filter::Uncategorized);
                let cat = self.category.read(cx).value().trim().to_owned();
                self.reset_selection(w, cx);
                self.totp_poll = Instant::now() - Duration::from_secs(10);
                if op == "save" && follow {
                    self.filter = if cat.is_empty() {
                        Filter::Uncategorized
                    } else {
                        Filter::Category(cat)
                    }
                }
                self.back(w, cx);
            }
            "delete" | "hide" | "pin" => {
                if op == "delete" {
                    self.totp_codes.clear();
                    self.totp_poll = Instant::now() - Duration::from_secs(10);
                }
                if let Filter::Category(ref cat) = self.filter
                    && !self.rows.iter().any(|r| r.category == *cat)
                {
                    self.filter = Filter::All
                }
            }
            "lock" => {
                self.totp_codes.clear();
                self.back(w, cx);
            }
            "disable" => self.backup_enabled = false,
            "configure" => self.backup_enabled = true,
            _ => {}
        }
        cx.notify()
    }
    fn back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.transfer {
            cx.quit();
            return;
        }
        self.prompt = None;
        self.editing = None;
        self.wipe(w, cx);
        self.page = Page::Browse;
        self.focus.focus(w, cx);
        cx.notify()
    }
    fn start_edit(&mut self, id: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let row = id.and_then(|i| self.rows.iter().find(|r| r.id == i));
        if id.is_some() && row.is_none() {
            return;
        }
        let name = row.map_or(String::new(), |r| r.name.clone());
        let cat = row.map_or_else(|| self.fallback(), |r| r.category.clone());
        let user = row.map_or(String::new(), |r| r.username.clone());
        self.name.update(cx, |s, cx| {
            s.set_value(name, w, cx);
            s.focus(w, cx)
        });
        self.category.update(cx, |s, cx| s.set_value(cat, w, cx));
        self.username.update(cx, |s, cx| s.set_value(user, w, cx));
        self.clear_totp = false;
        self.wipe(w, cx);
        self.editing = id;
        self.page = Page::Edit;
        self.notice.clear();
        cx.notify();
    }
    fn fallback(&self) -> String {
        match &self.filter {
            Filter::Category(s) => s.clone(),
            _ => String::new(),
        }
    }

    fn action(
        &mut self,
        op: &'static str,
        ids: Vec<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.pending.is_some() {
            return;
        }
        if op == "cancel" {
            self.notice.clear();
            if let Some((ask, _)) = self.prompt.take() {
                if matches!(ask, "importConfirm" | "restoreConfirm") {
                    self.send("cancel", json!({}), cx)
                }
                if ask == "deleteConfirm" {
                    self.selected.clear()
                }
                cx.notify();
            } else if self.page == Page::Browse {
                cx.quit()
            } else {
                self.back(w, cx)
            }
            return;
        }
        if self.prompt.is_some() && op != "accept" {
            return;
        }
        let op = if op == "accept" {
            let Some((op, _)) = self.prompt.take() else {
                return;
            };
            op
        } else {
            op
        };
        let mut body = json!({"ids":ids});
        let mut call = op;
        match op {
            "add" => {
                self.start_edit(None, w, cx);
                return;
            }
            "edit" => {
                self.editing = ids.first().copied();
            }
            "save" => {
                body["ids"] = json!(self.editing.into_iter().collect::<Vec<_>>());
                body["name"] = json!(self.name.read(cx).value().as_str());
                body["category"] = json!(self.category.read(cx).value().as_str());
                body["username"] = json!(self.username.read(cx).value().as_str());
                body["totp"] = json!(self.totp.read(cx).value().as_str());
                body["clearTotp"] = json!(self.clear_totp);
                if !self.transfer && self.editing.is_none() {
                    body["password"] = json!(self.password.read(cx).value().as_str());
                }
                self.clear_totp = false;
                self.wipe(w, cx);
            }
            "delete" => {
                if ids.is_empty() {
                    return;
                }
                self.selected = ids.iter().copied().collect();
                self.prompt = Some((
                    "deleteConfirm",
                    format!("确认删除选中的 {} 条密码？此操作无法撤销。", ids.len()),
                ));
            }
            "deleteConfirm" => {
                call = "delete";
                body["ids"] = json!(self.selected);
            }
            "import" => body["category"] = json!(self.fallback()),
            "configure" => {
                if self.master.read(cx).value() != self.confirm.read(cx).value() {
                    self.failed = true;
                    self.notice = "两次主密码不一致。".into();
                    cx.notify();
                    return;
                }
                self.prompt = Some((
                    "configureConfirm",
                    "确认更新备份目录和主密码并立即备份？旧备份仍需原主密码。".into(),
                ));
            }
            "disable" => {
                self.prompt = Some((
                    "disableConfirm",
                    "确认停用自动备份？已保存的备份文件会保留。".into(),
                ))
            }
            "disableConfirm" => {
                call = "disable";
                self.wipe(w, cx)
            }
            "restore" | "configureConfirm" => {
                body["master"] = json!(self.master.read(cx).value().as_str());
                if op == "configureConfirm" {
                    call = "configure";
                    body["folder"] = json!(self.folder.read(cx).value().as_str());
                    body["confirm"] = json!(self.confirm.read(cx).value().as_str());
                }
                self.wipe(w, cx);
            }
            "lock" | "backup" => self.wipe(w, cx),
            _ => {}
        }
        if self.prompt.is_some() {
            self.focus.focus(w, cx);
            cx.notify();
            return;
        }
        self.send(call, body, cx)
    }
    fn keys(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &e.keystroke;
        let ctrl = key.modifiers.control;
        if self.busy {
            return;
        }
        if key.key == "escape" {
            if self.page == Page::Browse && self.prompt.is_none() && !self.selected.is_empty() {
                self.selected.clear();
                self.anchor = None;
                cx.notify()
            } else {
                self.action("cancel", vec![], w, cx)
            }
        } else if self.prompt.is_some() {
            return;
        } else if self.page == Page::Browse {
            if ctrl && key.key == "f" {
                self.search.update(cx, |s, cx| s.focus(w, cx))
            } else if ctrl && key.key == "n" {
                self.action("add", vec![], w, cx)
            } else if self.search.read(cx).focus_handle(cx).is_focused(w) {
                return;
            } else if ctrl && key.key == "a" {
                self.select_all(cx)
            } else if key.key == "delete" && !self.selected.is_empty() {
                self.action("delete", self.selected.iter().copied().collect(), w, cx)
            } else if key.key == "enter" && self.selected.len() == 1 {
                let ids: Vec<usize> = self.selected.iter().copied().collect();
                if ctrl && key.modifiers.shift {
                    self.action("typeLogin", ids, w, cx)
                } else if ctrl {
                    self.action("typePassword", ids, w, cx)
                } else {
                    self.action("copy", ids, w, cx)
                }
            } else {
                return;
            }
        } else if self.page == Page::Edit && key.key == "enter" && ctrl {
            self.action("save", vec![], w, cx)
        } else {
            return;
        }
        cx.stop_propagation();
        w.prevent_default();
    }
}
impl Render for Vault {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = GpuiPalette::from_tokens(self.dark, &self.accent);
        let body = if !self.initialized {
            div().flex_1().into_any_element()
        } else if self.busy || self.prompt.is_some() {
            self.confirmation(&p, cx)
        } else if self.page == Page::Browse {
            self.browse(&p, w, cx)
        } else {
            self.form(&p, cx)
        };
        let status = if self.failed {
            p.danger
        } else if self.notice.is_empty() {
            p.text_muted
        } else {
            p.text_secondary
        };
        let notice = if self.busy {
            tr("正在处理…")
        } else if !self.notice.is_empty() {
            tr(&self.notice)
        } else if self.page == Page::Browse {
            tr("双击复制密码，30 秒后自动清除剪贴板。")
        } else {
            tr("描述和分类始终可见，请勿填写密码。")
        };
        v_flex()
            .size_full()
            .bg(p.window_bg)
            .text_color(p.text_primary)
            .text_size(crate::typography::fpx(crate::typography::TYPE_BODY))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::keys))
            .child(
                TitleBar::new()
                    .bg(p.sidebar_bg)
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(
                        h_flex()
                            .h_full()
                            .items_center()
                            .gap(px(8.))
                            .pl(px(14.))
                            .child(lucide_svg("shield-check", 16.).text_color(p.accent_text))
                            .child(div().text_size(fpx(TYPE_BODY)).child(self.title.clone())),
                    ),
            )
            .child(body)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .min_h(px(42.))
                    .px(px(16.))
                    .py(px(6.))
                    .gap(px(10.))
                    .items_center()
                    .bg(p.status_bar_bg)
                    .border_t_1()
                    .border_color(p.divider)
                    .child(
                        lucide_svg(if self.unlocked { "lock-open" } else { "lock" }, 14.)
                            .text_color(if self.unlocked {
                                p.success
                            } else {
                                p.text_muted
                            }),
                    )
                    .child(
                        div()
                            .text_size(fpx(TYPE_CAPTION))
                            .text_color(p.text_secondary)
                            .child(tr(if self.unlocked {
                                "已解锁"
                            } else {
                                "已锁定"
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(fpx(TYPE_CAPTION))
                            .text_color(status)
                            .child(notice),
                    )
                    .when(
                        self.unlocked && !self.busy && self.prompt.is_none() && !self.transfer,
                        |r| {
                            r.child(
                                div()
                                    .id("vault-lock")
                                    .cursor_pointer()
                                    .rounded(px(6.))
                                    .px(px(10.))
                                    .py(px(5.))
                                    .text_size(fpx(TYPE_CAPTION))
                                    .text_color(p.accent_text)
                                    .hover(move |s| s.bg(p.accent_soft))
                                    .child(tr("立即锁定"))
                                    .on_click(
                                        cx.listener(|v, _, w, cx| v.action("lock", vec![], w, cx)),
                                    ),
                            )
                        },
                    ),
            )
    }
}
