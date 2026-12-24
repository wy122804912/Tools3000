use super::*;
use engine::{Output, Request, ToolError, MAX_INPUT_BYTES};
use std::io::{Cursor, Read};

pub(super) enum Source {
    Run(String, Vec<u8>),
    SendCurl(String, Arc<std::sync::atomic::AtomicBool>, String),
    Paste(String),
    Preview(String),
    Delimited {
        input: String,
        custom: String,
        preview: bool,
    },
    Bitmap(Vec<u8>),
    File(PathBuf),
    History(Category, String),
    Swap(String, String),
}

pub(super) struct Processed {
    pub options: Options,
    pub input: String,
    pub delimiter: String,
    pub large: Option<Arc<Document>>,
    pub output: Option<Arc<Document>>,
    pub media: Output,
    pub error: Option<ToolError>,
    pub warning: Option<String>,
}

pub(super) fn process(
    source: Source,
    mut options: Options,
    root: &Path,
    limits: Limits,
) -> Result<Processed, String> {
    let draft = options.tool == Tool::Curl && matches!(source, Source::Paste(_));
    let mut restored = None;
    let mut transfer = None;
    let mut delimiter = String::new();
    let mut record = options.tool != Tool::Password && !draft;
    let (input, bytes) = match source {
        Source::Run(input, b) => (input, b),
        Source::SendCurl(text, cancel, env_vars) if options.tool == Tool::Curl => {
            transfer = Some((cancel, env_vars));
            (text, vec![])
        }
        Source::SendCurl(..) => return Err("Invalid Bash cURL".into()),
        Source::Paste(s) => (s, vec![]),
        Source::Delimited {
            input,
            custom,
            preview,
        } => {
            record = !preview;
            delimiter = custom;
            (input, vec![])
        }
        Source::Preview(s) => {
            record = false;
            (s, vec![])
        }
        Source::Swap(input, output) => {
            record = false;
            restored = Some(Output {
                output,
                ..Default::default()
            });
            (input, vec![])
        }
        Source::Bitmap(b) => {
            let mut buf = Cursor::new(Vec::new());
            image::load_from_memory(&b)
                .and_then(|img| img.write_to(&mut buf, image::ImageFormat::Png))
                .map_err(|_| tr("无法读取图片").to_string())?;
            (String::new(), buf.into_inner())
        }
        Source::File(path) => {
            let mut b = Vec::new();
            fs::File::open(path)
                .and_then(|f| f.take(MAX_INPUT_BYTES as u64 + 1).read_to_end(&mut b))
                .map_err(|_| tr("文件读取失败").to_string())?;
            if b.len() > MAX_INPUT_BYTES {
                return Err(tr("文件不能超过 10 MiB").to_string());
            }
            if options.image_input() {
                (String::new(), b)
            } else {
                (
                    String::from_utf8(b).map_err(|_| tr("文件必须为 UTF-8 编码").to_string())?,
                    vec![],
                )
            }
        }
        Source::History(cat, id) => {
            let (req, result) = history::restore(root, cat, &id)?;
            options = req.options;
            delimiter = req.delimiter;
            record = false;
            restored = Some(result);
            (req.input, req.bytes)
        }
    };
    let mut req = Request {
        delimiter,
        options,
        input,
        bytes,
    };
    if options.tool == Tool::Json && req.input.starts_with('\u{feff}') {
        req.input.remove(0);
    }
    // Neither pasting a command nor loading its snapshot is permission to send.
    let result = match (restored, transfer.as_ref()) {
        (Some(output), _) => Ok(output),
        (None, Some((cancel, env_vars))) => {
            let expanded = engine::curl_env::expand_placeholders(&req.input, env_vars);
            engine::send_curl(&expanded, options, cancel)
        }
        _ if draft => Ok(Output::default()),
        _ => engine::run(&req),
    };
    if transfer.is_some_and(|(cancel, _)| cancel.load(std::sync::atomic::Ordering::Acquire)) {
        return Err("HTTP request failed".into());
    }
    let (mut media, error) = match result {
        Ok(v) => (v, None),
        Err(e) => (Output::default(), Some(e)),
    };
    let warning = if record && error.is_none() && limits.enabled {
        // Respect disabling or lowering limits in the settings window even
        // when the conversion started before the last settings change.
        let fresh = runtime::Config::read(root, &mut None)
            .map(|cfg| cfg.limits[usize::from(options.tool != Tool::Json)])
            .unwrap_or(limits);
        history::save(root, &req, &media, fresh).err()
    } else {
        None
    };
    if options.tool == Tool::Statistics && error.is_none() {
        media.output = super::live::report(media.statistics);
    }
    let output = (error.is_none() && !draft).then(|| {
        Arc::new(Document::new(
            Arc::new(std::mem::take(&mut media.output)),
            matches!(options.tool, Tool::Json | Tool::Token)
                || (options.tool == Tool::Curl && media.format == "json"),
        ))
    });
    let mut input = req.input;
    let large = (!options.live()
        && (input.len() > 192 * 1024 || input.lines().take(10001).count() > 10000))
        .then(|| Arc::new(Document::new(Arc::new(std::mem::take(&mut input)), false)));
    Ok(Processed {
        delimiter: req.delimiter,
        options,
        input,
        large,
        output,
        media,
        error,
        warning,
    })
}

impl Toolbox {
    pub(super) fn run(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.options.tool == Tool::Curl {
            if self.busy {
                return;
            }
            self.reset_result();
            let pending = engine::PendingRequest::default();
            let env_vars = self.active_curl_env_vars();
            let source = Source::SendCurl(self.input(cx), pending.0.clone(), env_vars);
            self.pending_http = Some(pending);
            self.submit(source, w, cx);
            return;
        }
        if self.options.tool == Tool::Password {
            self.options.password = engine::Password {
                length: self.length.read(cx).value().trim().parse().unwrap_or(0),
                count: self.count.read(cx).value().trim().parse().unwrap_or(0),
                groups: self.groups,
            };
            self.submit(Source::Run(String::new(), vec![]), w, cx);
            return;
        }
        if self.options.image_input() && self.media.image_bytes.is_empty() {
            self.pick(w, cx);
            return;
        }
        let input = self.input(cx);
        if self.options.tool == Tool::Statistics && (input.is_empty() || !self.limits().enabled) {
            return;
        }
        let bytes = if self.options.image_input() {
            self.media.image_bytes.clone()
        } else {
            Vec::new()
        };
        self.submit(Source::Run(input, bytes), w, cx);
    }

    pub(super) fn submit(&mut self, source: Source, w: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let options = self.options;
        let limits = self.limits();
        let preview = matches!(source, Source::Preview(_));
        let sending = matches!(source, Source::SendCurl(..));
        if !sending {
            self.pending_http = None;
        }
        let keep = preview
            || sending
            || (matches!(source, Source::Run(..))
                && (self.large.is_some() || self.options.tool != Tool::Image));
        let source = if options.list_tool() {
            match source {
                Source::Preview(input) | Source::Run(input, _) => Source::Delimited {
                    input,
                    preview,
                    custom: self.pack_list(if options.join_with == engine::JoinWith::Custom {
                        self.custom_delimiter.read(cx).value().to_string()
                    } else {
                        String::new()
                    }, cx),
                },
                other => other,
            }
        } else {
            source
        };
        self.busy = true;
        self.generation += 1;
        let version = self.generation;
        self.fail = None;
        self.note = tr("处理中…").into();
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { process(source, options, &root, limits) })
                .await;
            let _ = this.update_in(cx, |this, w, cx| {
                if version != this.generation {
                    return;
                }
                this.busy = false;
                this.pending_http = None;
                match result {
                    Ok(data) => {
                        if !this.config.allows(data.options.tool) { return; }
                        let old = this.options;
                        this.options = data.options;
                        if old.tool != this.options.tool
                            || old.image_input() != this.options.image_input()
                        {
                            this.searching = false;
                            this.focus_input(w, cx);
                        }
                        if !preview {
                            this.remember();
                        }
                        if !keep && this.options.list_tool() {
                            let custom = this.unpack_list(data.delimiter, w, cx);
                            this.custom_delimiter
                                .update(cx, |field, cx| field.set_value(custom, w, cx));
                        }
                        if !keep || data.large.is_some() {
                            match this.options.tool {
                                Tool::Calculator => this
                                    .expression
                                    .update(cx, |ed, cx| ed.set_value(data.input, w, cx)),
                                Tool::Statistics => this
                                    .stats_text
                                    .update(cx, |ed, cx| ed.set_value(data.input, w, cx)),
                                _ => this
                                    .editor
                                    .update(cx, |ed, cx| ed.set_value(data.input, w, cx)),
                            }
                            this.large = data.large;
                            this.input_scroll = Default::default();
                        }
                        this.selection.reset();
                        this.output = data.output;
                        this.result_scroll = Default::default();
                        this.hit = 0..0;
                        this.media = data.media;
                        this.preview = (!this.media.preview_png.is_empty()).then(|| {
                            Arc::new(Image::from_bytes(
                                gpui_kit::ImageFormat::Png,
                                std::mem::take(&mut this.media.preview_png),
                            ))
                        });
                        this.fail = data.error;
                        this.note = if let Some(problem) = data.warning {
                            format!("{} · {}", tr("历史保存失败"), errors::localize(&problem))
                        } else if this.options.tool == Tool::Curl && this.media.http.is_none() {
                            this.focus_input(w, cx);
                            String::new()
                        } else if this.options.tool == Tool::Curl && !sending {
                            crate::i18n::t_str("devToolboxCurl.restored")
                        } else if preview {
                            String::new()
                        } else if options.live() && keep && limits.enabled && this.fail.is_none() {
                            tr("已保存").to_string()
                        } else {
                            tr("已完成").to_string()
                        };
                        if this.large.is_some() || this.options.image_input() {
                            this.focus_input(w, cx);
                        }
                        this.fit_text(cx);
                        this.locate_error(w, cx);
                        if !preview && this.show_history {
                            this.refresh(w, cx);
                        }
                    }
                    Err(e) => {
                        this.reset_result();
                        this.note = errors::localize(&e)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn pick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(w, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |this, w, cx| this.file(path, w, cx));
                }
            }
        })
        .detach();
    }

    pub(super) fn file(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        let json = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        let tool = if json {
            Tool::Json
        } else if self.options.tool == Tool::Qr {
            Tool::Qr
        } else {
            Tool::Image
        };
        if !self.config.allows(tool) { return; }
        if self.options.tool != tool {
            self.kind = None;
            self.reset_history_panel();
            self.revision += 1;
        }
        self.clear(w, cx);
        self.options.tool = tool;
        self.options.pretty = true;
        if tool == Tool::Qr {
            self.options.qr_generate = false;
        } else if tool == Tool::Image {
            self.options.image_encode = true;
        }
        self.focus_input(w, cx);
        self.submit(Source::File(path), w, cx);
    }

    pub(super) fn save_as(&mut self, picture: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.options.tool == Tool::Password {
            return;
        }
        let Some(doc) = self.output.as_ref() else {
            return;
        };
        let (name, bytes) = if picture {
            (
                if self.options.tool == Tool::Qr && self.options.qr_generate {
                    "qrcode.png".to_owned()
                } else {
                    format!("image.{}", self.media.format)
                },
                self.media.image_bytes.clone(),
            )
        } else {
            (
                if matches!(self.options.tool, Tool::Json | Tool::Token)
                    || (self.options.tool == Tool::Curl && self.media.format == "json")
                {
                    "result.json"
                } else {
                    "result.txt"
                }
                .to_string(),
                doc.text.as_bytes().to_vec(),
            )
        };
        let rx = cx.prompt_for_new_path(&self.root, Some(&name));
        cx.spawn_in(w, async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let result = cx
                    .background_executor()
                    .spawn(async move { fs::write(path, bytes) })
                    .await;
                let _ = this.update_in(cx, |this, _, cx| {
                    this.note = if result.is_ok() {
                        tr("已保存")
                    } else {
                        tr("保存失败")
                    }
                    .to_string();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn reset_history_panel(&mut self) {
        self.editing = None;
        self.history_error = None;
        self.history_scroll = Default::default();
        self.rows.clear();
    }

    pub(super) fn save_remark(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.editing.clone() {
            let text = self.remark.read(cx).value().to_string();
            self.change_history(history::Change::Remark(id, text), w, cx);
        }
    }

    pub(super) fn change_history(
        &mut self,
        change: history::Change,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.changing_history || self.options.tool == Tool::Password {
            return;
        }
        let category = Category::from(self.options.tool);
        let root = self.root.clone();
        let to_top = matches!(change, history::Change::Pin(_, true));
        let close_editor = matches!(change, history::Change::Remark(..) | history::Change::Clear);
        self.changing_history = true;
        self.history_error = None;
        self.confirm = false;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { history::change(&root, category, change) })
                .await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.changing_history = false;
                if this.show_history && Category::from(this.options.tool) == category {
                    match result {
                        Ok(()) => {
                            if close_editor {
                                this.editing = None;
                                this.focus_input(w, cx);
                            }
                            if to_top {
                                this.history_scroll
                                    .scroll_to_item_strict(0, gpui_kit::ScrollStrategy::Top);
                            }
                            // 写入完成后以最新搜索条件刷新，防止并发搜索覆盖刚保存的修改。
                            this.refresh(w, cx);
                        }
                        Err(message) => this.history_error = Some(errors::localize(&message)),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.options.tool == Tool::Password {
            return;
        }
        self.confirm = false;
        let root = self.root.clone();
        let category = self.options.tool.into();
        let limits = self.limits();
        let query = self.filter.read(cx).value().to_string();
        let debounce = !query.is_empty();
        self.revision += 1;
        let version = self.revision;
        cx.spawn_in(w, async move |this, cx| {
            if debounce {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                if this
                    .update_in(cx, |this, _, _| this.revision != version)
                    .unwrap_or(true)
                {
                    return;
                }
            }
            let (rows, root, revision) = cx
                .background_executor()
                .spawn(async move {
                    let revision = history::revision(&root, category);
                    (
                        history::list(&root, category, limits, &query),
                        root,
                        revision,
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                if version == this.revision {
                    match rows {
                        Ok(rows) => this.rows = rows.into_iter().filter(|r| this.config.allows(r.options.tool)).collect(),
                        Err(e) => this.history_error = Some(errors::localize(&e)),
                    }
                    cx.notify();
                }
            });
            // Watch the immutable index replacement, not the bodies. A new
            // query owns a new revision and retires this watcher automatically.
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let path = root.clone();
                let changed = cx
                    .background_executor()
                    .spawn(async move { history::revision(&path, category) != revision })
                    .await;
                let keep_watching = this.update_in(cx, |this, w, cx| {
                    if this.revision != version || !this.show_history {
                        return false;
                    }
                    if changed && this.editing.is_none() && !this.confirm && !this.changing_history
                    {
                        this.refresh(w, cx);
                        return false;
                    }
                    true
                });
                if !keep_watching.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn disabled() -> Limits {
        Limits {
            enabled: false,
            ..Default::default()
        }
    }

    #[test]
    fn curl_paste_and_offline_restore_do_not_send_or_record() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let command = format!("curl http://{}/", listener.local_addr().unwrap());
        let root = std::env::temp_dir().join(format!("t3k-curl-jobs-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let opts = Options {
            tool: Tool::Curl,
            ..Default::default()
        };
        let limits = Limits::default();
        let draft = process(Source::Paste(command.clone()), opts, &root, limits).unwrap();
        assert_eq!(draft.input, command);
        assert!(draft.error.is_none() && draft.output.is_none());
        assert!(history::list(&root, Category::Curl, limits, "")
            .unwrap()
            .is_empty());
        let response = engine::HttpResponse {
            method: "GET".into(),
            host: "127.0.0.1".into(),
            status: 200,
            elapsed_ms: 12,
            body: r#"{"test":1}"#.into(),
        };
        let req = Request {
            options: opts,
            input: command.clone(),
            ..Default::default()
        };
        let saved = history::save(&root, &req, &engine::http_output(response, opts), limits)
            .unwrap()
            .unwrap();
        let restored = process(
            Source::History(Category::Curl, saved.id),
            opts,
            &root,
            limits,
        )
        .unwrap();
        assert_eq!(restored.input, command);
        assert_eq!(
            restored.output.unwrap().text.as_str(),
            "{\n  \"test\": 1\n}"
        );
        assert_eq!(restored.media.http.unwrap().elapsed_ms, 12);
        assert!(listener.accept().is_err());
        let records = history::list(&root, Category::Curl, limits, "").unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].timestamp_ms, saved.timestamp_ms);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn file_bom_large_json_and_full_result_at_limit() {
        let root = std::env::temp_dir().join(format!("toolbox-json-test-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("输入 数据.json");
        let value = format!("\"{}\"", "x".repeat(MAX_INPUT_BYTES - 5));
        fs::write(&path, format!("\u{feff}{value}")).unwrap();
        let data = process(
            Source::File(path.clone()),
            Options::default(),
            &root,
            disabled(),
        )
        .unwrap();
        assert_eq!(data.large.unwrap().text.as_str(), value);
        assert_eq!(data.output.unwrap().text.as_str(), value);
        fs::write(&path, vec![b' '; MAX_INPUT_BYTES + 1]).unwrap();
        assert!(process(
            Source::File(path.clone()),
            Options::default(),
            &root,
            disabled()
        )
        .is_err());
        fs::remove_file(path).unwrap();
        assert!(!root.join("dev_toolbox/history").exists());
        let _ = fs::remove_dir(root);
    }

    #[test]
    fn image_original_survives_file_removal_and_replay_does_not_record() {
        let root = std::env::temp_dir().join(format!("toolbox-file-test-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("原图.png");
        image::RgbaImage::new(17, 12).save(&path).unwrap();
        let original = fs::read(&path).unwrap();
        let mut options = Options {
            tool: Tool::Image,
            ..Default::default()
        };
        let limits = Limits::default();
        let out = process(Source::File(path.clone()), options, &root, limits).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(out.media.image_bytes, original);
        let uri = format!("data:image/png;base64,{}", out.output.unwrap().text);
        options.image_encode = false;
        let decoded = process(Source::Paste(uri.clone()), options, &root, limits).unwrap();
        assert_eq!(decoded.media.image_bytes, original);
        let cat = Category::Codec;
        let rows = history::list(&root, cat, limits, "").unwrap();
        assert_eq!(rows.len(), 2);
        let replay = process(
            Source::History(cat, rows[0].id.clone()),
            options,
            &root,
            limits,
        )
        .unwrap();
        assert_eq!(replay.media.image_bytes, original);
        assert_eq!(replay.input, uri);
        let saved = history::list(&root, cat, limits, "").unwrap();
        assert_eq!(saved[0].timestamp_ms, rows[0].timestamp_ms);
        history::clear(&root, cat).unwrap();
    }

    #[test]
    fn previews_do_not_record_inputs_but_explicit_runs_are_restorable() {
        let root = std::env::temp_dir().join(format!(
            "t3k-preview-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
        fs::create_dir(&root).unwrap();
        let limits = Limits::default();
        for (tool, input) in [(Tool::Calculator, "123*2"), (Tool::Statistics, "Hello\n猫")] {
            let opts = Options {
                tool,
                ..Default::default()
            };
            let preview = process(Source::Preview(input.into()), opts, &root, limits).unwrap();
            assert!(preview.error.is_none());
            assert!(!root.join("dev_toolbox").exists());
            if tool == Tool::Calculator {
                assert_eq!(preview.output.unwrap().text.as_str(), "246");
                let invalid =
                    process(Source::Run("3/0".into(), vec![]), opts, &root, limits).unwrap();
                assert!(invalid.error.is_some());
                assert!(!root.join("dev_toolbox").exists());
            } else {
                assert_eq!(preview.media.statistics.lines, 2);
                assert_eq!(preview.media.statistics.bytes, 9);
            }
        }
        for (tool, input) in [(Tool::Calculator, "123*2"), (Tool::Statistics, "Hello\n猫")] {
            let opts = Options {
                tool,
                ..Default::default()
            };
            let run = process(Source::Run(input.into(), vec![]), opts, &root, limits).unwrap();
            let rows = history::list(&root, Category::Codec, limits, "").unwrap();
            let rec = rows.iter().find(|r| r.options.tool == tool).unwrap();
            let restored = process(
                Source::History(Category::Codec, rec.id.clone()),
                opts,
                &root,
                limits,
            )
            .unwrap();
            assert_eq!(restored.input, input);
            assert_eq!(restored.output.unwrap().text, run.output.unwrap().text);
        }
        assert_eq!(
            history::list(&root, Category::Codec, limits, "")
                .unwrap()
                .len(),
            2
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn limits_are_independent_and_invalid_settings_fall_back() {
        let c = runtime::Config::parse(
            &serde_json::json!({"dev_toolbox":{"jsonMaxItems":10,"codecMaxDays":0,"codecMaxMiB":8,"codecHistoryEnabled":false}}),
        );
        assert!(!c.enabled);
        assert_eq!(
            c.limits[0],
            Limits {
                max_items: 10,
                ..Default::default()
            }
        );
        assert_eq!(
            c.limits[1],
            Limits {
                max_mib: 8,
                enabled: false,
                ..Default::default()
            }
        );
    }
}
