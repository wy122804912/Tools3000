//! Standalone native developer tools. Only preferences are exchanged with
//! the host; documents and images never travel through its IPC channel.
mod backend_views;
mod diff_view;
mod document;
pub(crate) mod engine;
mod errors;
mod history;
mod jobs;
mod live;
mod private_clipboard;
mod runtime;
mod selection;
mod sys_env_views;
mod sets_view;
mod table_view;
mod view;

use crate::{i18n::tr_zh as tr, theme_bridge::GpuiPalette};
use document::Document;
use engine::{Encoding, Options, Tool, Unit};
use gpui_kit::component::{
    h_flex,
    input::{EditorState, InputEvent, InputState, TextareaState},
    v_flex,
};
use gpui_kit::{
    div, px, App, AppContext as _, ClipboardEntry, ClipboardItem, Context, Entity, Image,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, UniformListScrollHandle, Window,
};
use history::{Category, Limits};
use jobs::Source;
pub use engine::hosts::hosts_save_helper;
pub use runtime::{claim_instance, open};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

struct Toolbox {
    root: PathBuf,
    pid: u32,
    diff_launch_override: bool,
    sets: sets_view::SetsState,
    table: table_view::TableState,
    diff: diff_view::DiffState,
    backend: backend_views::BackendViewsState,
    sysenv: sys_env_views::SysEnvState,
    config: runtime::Config,
    dark: bool,
    accent: String,
    options: Options,
    panels: Entity<gpui_kit::component::ResizableState>,
    reflow: Option<gpui_kit::Task<()>>,
    focus: gpui_kit::FocusHandle,
    length: Entity<InputState>,
    count: Entity<InputState>,
    groups: [bool; 4],
    editor: Entity<EditorState>,
    expression: Entity<InputState>,
    custom_delimiter: Entity<InputState>,
    stats_text: Entity<TextareaState>,
    live_task: Option<gpui_kit::Task<()>>,
    search: Entity<InputState>,
    filter: Entity<InputState>,
    remark: Entity<InputState>,
    editing: Option<String>,
    changing_history: bool,
    history_error: Option<String>,
    history_scroll: UniformListScrollHandle,
    large: Option<Arc<Document>>,
    output: Option<Arc<Document>>,
    input_scroll: UniformListScrollHandle,
    result_scroll: UniformListScrollHandle,
    selection: selection::Selection,
    preview: Option<Arc<Image>>,
    media: engine::Output,
    fail: Option<engine::ToolError>,
    note: String,
    busy: bool,
    pending_http: Option<engine::PendingRequest>,
    generation: u64,
    show_history: bool,
    rows: Vec<history::Record>,
    kind: Option<Tool>,
    pretty_filter: Option<bool>,
    revision: u64,
    paused: [bool; 3],
    confirm: bool,
    searching: bool,
    hit: std::ops::Range<usize>,
    menu: Option<bool>,
}

impl Toolbox {
    pub(super) fn refresh_placeholders(&self, w: &mut Window, cx: &mut Context<Toolbox>) {
        self.expression.update(cx, |ed, cx| ed.set_placeholder(SharedString::from("123*2"), w, cx));
        self.stats_text.update(cx, |ed, cx| ed.set_placeholder(tr("输入文字…"), w, cx));
        self.search.update(cx, |ed, cx| ed.set_placeholder(tr("搜索结果"), w, cx));
        self.filter.update(cx, |ed, cx| ed.set_placeholder(tr("搜索内容或备注"), w, cx));
        self.remark.update(cx, |ed, cx| ed.set_placeholder(tr("留空可清除备注"), w, cx));
        self.custom_delimiter.update(cx, |ed, cx| ed.set_placeholder(tr("自定义分隔符"), w, cx));
        self.sets.refresh_placeholders(w, cx);
        self.table.refresh_placeholders(w, cx);
        self.backend.refresh_placeholders(w, cx);
        self.diff.refresh_placeholders(w, cx);
    }

    fn new(
        root: PathBuf,
        pid: u32,
        dark: bool,
        accent: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 编辑器内置搜索会先消费 Escape，在分发输入控件动作前统一关闭当前工具箱。
        let handle = w.window_handle();
        cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            let mods = key.modifiers;
            if window.window_handle() == handle
                && key.key.eq_ignore_ascii_case("escape")
                && !mods.control
                && !mods.alt
                && !mods.platform
                && !mods.shift
            {
                cx.stop_propagation();
                window.remove_window();
            }
        })
        .detach();
        let expression = cx.new(|cx| InputState::new(w, cx).placeholder("123*2"));
        let stats_text = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder(tr("输入文字…"))
                .rows(7)
                .soft_wrap(true)
        });
        cx.subscribe_in(&expression, w, |this, _, event: &InputEvent, w, cx| {
            if this.options.tool == Tool::Calculator {
                match event {
                    InputEvent::Change => this.preview_live(w, cx),
                    InputEvent::PressEnter { .. } => this.run(w, cx),
                    _ => {}
                }
            }
        })
        .detach();
        cx.subscribe_in(&stats_text, w, |this, _, event: &InputEvent, w, cx| {
            if this.options.tool == Tool::Statistics && matches!(event, InputEvent::Change) {
                this.preview_live(w, cx);
            }
        })
        .detach();
        let editor = cx.new(|cx| {
            EditorState::new(w, cx)
                .line_number(true)
                .folding(false)
                .soft_wrap(true)
                .smart_indent(false)
        });
        let defaults = engine::Password::default();
        let length = cx.new(|cx| InputState::new(w, cx).default_value(defaults.length.to_string()));
        let count = cx.new(|cx| InputState::new(w, cx).default_value(defaults.count.to_string()));
        for field in [&length, &count] {
            cx.subscribe_in(field, w, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) && this.options.tool == Tool::Password {
                    this.reset_result();
                    cx.notify();
                }
            })
            .detach();
        }
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(tr("搜索结果")));
        let filter = cx.new(|cx| InputState::new(w, cx).placeholder(tr("搜索内容或备注")));
        let remark = cx.new(|cx| InputState::new(w, cx).placeholder(tr("留空可清除备注")));
        cx.subscribe_in(&remark, w, |this, _, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_remark(w, cx);
            }
        })
        .detach();
        let custom_delimiter = cx.new(|cx| InputState::new(w, cx).placeholder(tr("自定义分隔符")));
        cx.subscribe_in(
            &custom_delimiter,
            w,
            |this, _, event: &InputEvent, w, cx| {
                if this.options.list_tool()
                    && this.options.join_with == engine::JoinWith::Custom
                {
                    match event {
                        InputEvent::Change => this.preview_live(w, cx),
                        InputEvent::PressEnter { .. } => this.run(w, cx),
                        _ => {}
                    }
                }
            },
        )
        .detach();
        cx.subscribe_in(&editor, w, |this, _, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::Change) {
                this.large = None;
                if this.options.list_tool() {
                    this.preview_live(w, cx);
                } else {
                    this.reset_result();
                    cx.notify();
                }
            }
        })
        .detach();
        cx.subscribe_in(&filter, w, |this, _, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::Change) {
                this.history_scroll
                    .scroll_to_item(0, gpui_kit::ScrollStrategy::Top);
                this.refresh(w, cx)
            }
        })
        .detach();
        cx.subscribe_in(
            &search,
            w,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { shift, .. } => this.find(*shift, cx),
                InputEvent::Change => {
                    this.hit = 0..0;
                    this.find(false, cx);
                }
                _ => {}
            },
        )
        .detach();
        let mut options = fs::read(root.join("dev_toolbox/view.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Options>(&b).ok())
            .unwrap_or_default();
        let pending_diff = diff_view::read_and_consume_pending_diff(&root);
        let pending_open = read_and_consume_pending_open(&root);

        let mut stamp = None;
        let config = runtime::Config::read(&root, &mut stamp)
            .unwrap_or_else(|| runtime::Config::parse(&serde_json::Value::Null));
        let pending_diff = pending_diff.filter(|_| config.allows(Tool::Diff));
        let diff_launch_override = pending_diff.is_some();
        if !config.allows(options.tool) {
            options.tool = config.first_tool().unwrap_or_default();
        }
        if pid != 0 && !config.enabled && !diff_launch_override && pending_open.is_none() {
            cx.defer(|cx| cx.quit());
        }
        let folder = root.clone();
        let mut system = config.theme == "system";
        cx.spawn_in(w, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let path = folder.clone();
            let (alive, changed, modified, incoming_diff, incoming_open) = cx
                .background_executor()
                .spawn(async move {
                    let alive = pid == 0 || runtime::owner(pid).is_some();
                    let cfg = runtime::Config::read(&path, &mut stamp);
                    let incoming_diff = diff_view::read_and_consume_pending_diff(&path);
                    let incoming_open = read_and_consume_pending_open(&path);
                    (alive, cfg, stamp, incoming_diff, incoming_open)
                })
                .await;
            stamp = modified;
            if this
                .update_in(cx, |this, w, cx| {
                    if let Some(payload) = incoming_diff.filter(|_| changed.as_ref().unwrap_or(&this.config).allows(Tool::Diff)) {
                        this.diff_launch_override = true;
                        this.apply_pending_diff(payload, w, cx);
                    } else if let Some(payload) = incoming_open {
                        this.apply_pending_open(payload, w, cx);
                    }
                    if !alive
                        || (pid != 0
                            && !this.diff_launch_override
                            && changed.as_ref().is_some_and(|c| !c.enabled))
                    {
                        cx.quit();
                        return;
                    }
                    let mut dirty = this.options.tool == Tool::Time;
                    if let Some(cfg) = changed {
                        system = cfg.theme == "system";
                        if !cfg.language.is_empty() && cfg.language != crate::i18n::configured_tag()
                        {
                            crate::i18n::set_locale_state(&cfg.language, None, None, None, None);
                            crate::sync_theme_font_for_current_locale(cx);
                            this.refresh_placeholders(w, cx);
                        }
                        this.config = cfg;
                        if !this.config.allows(this.options.tool) {
                            this.show_history = false;
                            if let Some(next) = this.config.first_tool() {
                                this.switch(next, w, cx);
                            } else {
                                this.reset_result();
                            }
                        }
                        if this.kind.is_some_and(|tool| !this.config.allows(tool)) {
                            this.kind = None;
                        }
                        this.prune(cx);
                        if this.show_history {
                            this.refresh(w, cx);
                        }
                        dirty = true;
                    }
                    let dark = if system {
                        crate::detect_system_dark_mode()
                    } else {
                        match this.config.theme.as_str() {
                            "dark" => true,
                            "light" => false,
                            _ => this.dark,
                        }
                    };
                    let accent = &this.config.accent;
                    if dark != this.dark || (!accent.is_empty() && accent != &this.accent) {
                        this.dark = dark;
                        if !accent.is_empty() {
                            this.accent = accent.clone();
                        }
                        crate::apply_gpui_theme(dark, &this.accent, Some(w), cx);
                        dirty = true;
                    }
                    if dirty {
                        cx.notify()
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
        let panels = cx.new(|_| gpui_kit::component::ResizableState::default());
        cx.observe(&panels, |this, _, cx| this.fit_text(cx))
            .detach();
        let diff = diff_view::DiffState::new(w, cx);
        let backend = backend_views::BackendViewsState::new(w, cx);
        let sysenv = sys_env_views::SysEnvState::new(&root, w, cx);
        let mut this = Self {
            panels,
            reflow: None,
            root,
            pid,
            diff_launch_override,
            sets: sets_view::SetsState::new(w, cx),
            table: table_view::TableState::new(w, cx),
            diff,
            backend,
            sysenv,
            config,
            dark,
            accent,
            options,
            focus: cx.focus_handle(),
            length,
            count,
            groups: defaults.groups,
            editor,
            expression,
            custom_delimiter,
            stats_text,
            live_task: None,
            search,
            filter,
            remark,
            editing: None,
            changing_history: false,
            history_error: None,
            history_scroll: Default::default(),
            large: None,
            output: None,
            preview: None,
            media: Default::default(),
            fail: None,
            note: String::new(),
            busy: false,
            pending_http: None,
            generation: 0,
            show_history: false,
            rows: vec![],
            kind: None,
            pretty_filter: None,
            revision: 0,
            paused: [false; 3],
            confirm: false,
            searching: false,
            hit: 0..0,
            menu: None,
            input_scroll: Default::default(),
            result_scroll: Default::default(),
            selection: selection::Selection::new(cx),
        };
        this.prune(cx);
        if let Some(payload) = pending_diff {
            this.apply_pending_diff(payload, w, cx);
        } else if let Some(payload) = pending_open {
            this.apply_pending_open(payload, w, cx);
        } else {
            if this.options.auto_detect_clipboard {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    this.sysenv.detected_clip = engine::clip_detect::detect(&text);
                }
            }
            if this.options.tool == Tool::Env {
                this.refresh_path_inspection(cx);
            }
            this.focus_input(w, cx);
        }
        this
    }

    // Coalesce split-pane and window drags. Keep the previous rows visible until
    // layout for both new viewport widths is ready, even for a 10 MiB input.
    fn fit_text(&mut self, cx: &mut Context<Self>) {
        let sizes = self.panels.read(cx).sizes();
        if sizes.len() != 2 {
            return;
        }
        let columns = |n: usize| ((f32::from(sizes[n]) - 88.) / 8.8).clamp(6., 240.) as usize;
        let left = columns(0);
        let right = columns(1);
        let input = self.large.clone().filter(|d| d.columns != left);
        let output = self.output.clone().filter(|d| d.columns != right);
        self.reflow = None;
        if input.is_none() && output.is_none() {
            return;
        }
        let version = self.generation;
        self.reflow = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let results = cx
                .background_executor()
                .spawn(async move { (input.map(|d| d.wrap(left)), output.map(|d| d.wrap(right))) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != version {
                    return;
                }
                if let Some(d) = results.0 {
                    this.large = Some(d)
                }
                if let Some(d) = results.1 {
                    if !this.hit.is_empty() {
                        d.locate(this.hit.start, &this.result_scroll);
                    }
                    this.output = Some(d);
                }
                cx.notify();
            });
        }));
    }
    fn prune(&self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let limits = self.config.limits;
        cx.background_executor()
            .spawn(async move {
                for (cat, limit) in [
                    (Category::Json, limits[0]),
                    (Category::Codec, limits[1]),
                    (Category::Curl, limits[1]),
                ] {
                    let _ = history::prune(&root, cat, limit);
                }
            })
            .detach();
    }

    fn remember(&self) {
        let dir = self.root.join("dev_toolbox");
        if let Ok(data) = serde_json::to_vec(&self.options) {
            let _ = fs::create_dir_all(&dir).and_then(|_| fs::write(dir.join("view.json"), data));
        }
    }

    fn idx(&self) -> usize {
        usize::from(self.options.tool != Tool::Json)
    }
    // cURL has its own history and pause switch, sharing the codec retention policy.
    fn pause_index(&self) -> usize {
        if self.options.tool == Tool::Curl {
            2
        } else {
            self.idx()
        }
    }
    fn limits(&self) -> Limits {
        let mut limits = self.config.limits[self.idx()];
        limits.enabled &= !self.paused[self.pause_index()];
        limits
    }
    fn input(&self, cx: &App) -> String {
        match self.options.tool {
            Tool::Calculator => return self.expression.read(cx).value().to_string(),
            Tool::Statistics => return self.stats_text.read(cx).value().to_string(),
            _ => {}
        }
        self.large
            .as_ref()
            .map(|d| d.text.as_ref().clone())
            .unwrap_or_else(|| self.editor.read(cx).value().to_string())
    }
    fn reset_result(&mut self) {
        self.pending_http = None;
        self.live_task = None;
        self.generation += 1;
        self.busy = false;
        self.output = None;
        self.selection.reset();
        self.preview = None;
        self.media = Default::default();
        self.fail = None;
        self.note.clear();
        self.hit = 0..0;
    }
    fn focus_input(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.options.tool == Tool::Table {
            self.table.input.update(cx, |ed, cx| ed.focus(w, cx));
        } else if self.options.tool == Tool::Calculator {
            self.expression.update(cx, |ed, cx| ed.focus(w, cx));
        } else if self.options.tool == Tool::Statistics {
            self.stats_text.update(cx, |ed, cx| ed.focus(w, cx));
        } else if self.options.image_input() || self.large.is_some() {
            w.focus(&self.focus, cx)
        } else if self.options.tool == Tool::Password {
            self.length.update(cx, |field, cx| field.focus(w, cx));
        } else {
            self.editor.update(cx, |ed, cx| ed.focus(w, cx));
        }
    }
    fn clear(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reset_result();
        self.large = None;
        self.searching = false;
        self.clear_lists(w, cx);
        self.search.update(cx, |s, cx| s.set_value("", w, cx));
        self.menu = None;
        self.expression.update(cx, |ed, cx| ed.set_value("", w, cx));
        self.stats_text.update(cx, |ed, cx| ed.set_value("", w, cx));
        self.editor.update(cx, |ed, cx| ed.set_value("", w, cx));
        self.focus_input(w, cx);
        cx.notify();
    }
    fn switch(&mut self, tool: Tool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.config.allows(tool) || tool == self.options.tool {
            return;
        }
        self.options.tool = tool;
        self.revision += 1;
        self.confirm = false;
        if matches!(tool, Tool::Password | Tool::Table) {
            self.show_history = false;
        }
        if tool == Tool::Env && self.sysenv.path_entries.is_empty() {
            self.refresh_path_inspection(cx);
        }
        self.clear(w, cx);
        self.options.pretty = true;
        self.remember();
        self.reset_history_panel();
        self.kind = None;
        self.filter.update(cx, |i, cx| i.set_value("", w, cx));
        if self.show_history {
            self.refresh(w, cx)
        }
    }

    fn paste(&mut self, item: &ClipboardItem, w: &mut Window, cx: &mut Context<Self>) -> bool {
        for entry in item.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(paths) => {
                    if let Some(path) = paths.paths().first() {
                        self.file(path.clone(), w, cx);
                        return true;
                    }
                }
                ClipboardEntry::Image(image)
                    if matches!(self.options.tool, Tool::Image | Tool::Qr) =>
                {
                    if self.options.tool == Tool::Qr {
                        self.options.qr_generate = false;
                    } else {
                        self.options.image_encode = true;
                    }
                    self.clear(w, cx);
                    self.submit(Source::Bitmap(image.bytes.clone()), w, cx);
                    return true;
                }
                _ => {}
            }
        }
        let Some(text) = item.text() else {
            return false;
        };
        let ed = self.editor.read(cx);
        let complete = self.large.is_some() || ed.selected_range().len() == ed.value().len();
        match self.options.tool {
            Tool::Curl if complete && (self.large.is_some() || text.len() > 192 * 1024) => {
                self.submit(Source::Paste(text), w, cx);
            }
            Tool::Json if complete => {
                self.options.pretty = true;
                self.submit(Source::Paste(text), w, cx);
            }
            Tool::Image if complete || self.options.image_encode => {
                self.options.image_encode = false;
                self.submit(Source::Paste(text), w, cx);
            }
            _ => return false,
        }
        true
    }
    fn locate_error(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.options.live()
            || self.options.image_input()
            || matches!(self.options.tool, Tool::Password | Tool::Delimiter | Tool::Sets)
        {
            return;
        }
        if let Some(e) = &self.fail {
            if self.options.tool == Tool::Curl && e.range.is_empty() {
                return;
            }
            if let Some(doc) = &self.large {
                doc.locate(e.range.start, &self.input_scroll)
            } else {
                self.editor.update(cx, |ed, cx| {
                    ed.focus(w, cx);
                    ed.set_selected_range(e.range.clone(), cx)
                });
            }
        }
    }
    fn find(&mut self, reverse: bool, cx: &mut Context<Self>) {
        let Some(doc) = &self.output else { return };
        let q = self.search.read(cx).value();
        let text = &doc.text;
        if q.is_empty() {
            self.hit = 0..0
        } else {
            let offset = if reverse {
                text[..self.hit.start]
                    .rfind(q.as_str())
                    .or_else(|| text.rfind(q.as_str()))
            } else {
                text[self.hit.end..]
                    .find(q.as_str())
                    .map(|i| self.hit.end + i)
                    .or_else(|| text.find(q.as_str()))
            };
            if let Some(pos) = offset {
                self.hit = pos..pos + q.len();
                doc.locate(pos, &self.result_scroll);
                self.note.clear();
            } else {
                self.hit = 0..0;
                self.note = tr("未找到匹配项").to_string();
            }
        }
        cx.notify();
    }
    fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        let copied = if self.options.tool == Tool::Password {
            private_clipboard::copy(&text)
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            true
        };
        self.note = tr(if copied { "已复制" } else { "复制失败" }).to_string();
    }
    fn copy(&mut self, uri: bool, cx: &mut Context<Self>) {
        if let Some(out) = &self.output {
            let text = if uri {
                format!("data:{};base64,{}", self.media.mime(), out.text)
            } else {
                out.text.as_ref().clone()
            };
            self.copy_text(text, cx);
            cx.notify();
        }
    }

    fn apply_pending_open(
        &mut self,
        payload: PendingOpenPayload,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if payload.text.trim().is_empty() {
            return;
        }
        let desired = engine::clip_detect::detect_tool_for_open(&payload.text, &payload.tool);
        let Some(target) = self
            .config
            .allows(desired)
            .then_some(desired)
            .or_else(|| self.config.first_tool())
        else {
            return;
        };
        self.sysenv.detected_clip = None;
        self.show_history = false;
        self.switch(target, w, cx);
        match target {
            Tool::Cron => {
                self.backend
                    .cron_input
                    .update(cx, |ed, cx| ed.set_value(&payload.text, w, cx));
                self.backend.cron_result = engine::cron::analyze_cron(&payload.text);
            }
            Tool::Regex => {
                self.backend
                    .regex_text
                    .update(cx, |ed, cx| ed.set_value(&payload.text, w, cx));
            }
            Tool::BackendConvert => {
                self.backend
                    .convert_input
                    .update(cx, |ed, cx| ed.set_value(&payload.text, w, cx));
            }
            _ => {
                // Source::Paste keeps cURL as an unsent draft and never records history automatically.
                self.submit(Source::Paste(payload.text), w, cx);
            }
        }
        self.focus_input(w, cx);
        cx.notify();
    }
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PendingOpenPayload {
    tool: String,
    text: String,
    label: String,
    created_at_ms: i64,
}

fn read_and_consume_pending_open(root: &Path) -> Option<PendingOpenPayload> {
    let path = root.join("dev_toolbox_pending_open.json");
    if !path.is_file() {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let _ = fs::remove_file(&path);
    serde_json::from_slice::<PendingOpenPayload>(&bytes).ok()
}

#[cfg(test)]
mod pending_open_tests {
    use super::*;

    #[test]
    fn read_and_consume_pending_open_reads_once_and_removes_file() {
        let dir = std::env::temp_dir().join(format!(
            "t3k_dev_pending_open_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("dev_toolbox_pending_open.json");
        fs::write(
            &path,
            r##"{"tool":"auto","text":"curl https://example.com","label":"#42 ","createdAtMs":123}"##,
        )
        .unwrap();
        let first = read_and_consume_pending_open(&dir).expect("should read pending open");
        assert_eq!(first.tool, "auto");
        assert_eq!(first.text, "curl https://example.com");
        assert!(!path.exists());
        assert!(read_and_consume_pending_open(&dir).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
