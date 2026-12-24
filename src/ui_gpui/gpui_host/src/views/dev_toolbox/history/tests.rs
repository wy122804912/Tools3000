use super::*;
use Category::{Codec, Json};

// Tests are never given the host's application data directory.
struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("tools3000-toolbox-test-{}", id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if self.0.parent() == Some(std::env::temp_dir().as_path())
            && self
                .0
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("tools3000-toolbox-test-"))
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn request(tool: Tool, text: &str) -> Request {
    Request {
        options: Options {
            tool,
            ..Default::default()
        },
        input: text.into(),
        delimiter: String::new(),
        bytes: vec![],
    }
}

fn insert(root: &Path, request: &Request) -> Record {
    let result = engine::run(request).unwrap();
    save(root, request, &result, Limits::default())
        .unwrap()
        .unwrap()
}

#[test]
fn persistence_search_deduplication_and_independent_categories() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let limits = Limits::default();
    let mut req = request(
        Tool::Json,
        &format!(r#"{{"x":"{}关键词"}}"#, "a".repeat(120)),
    );
    let first = insert(root, &req);
    let second = insert(root, &request(Tool::Json, "[1]"));
    req.options.utc = true;
    assert_eq!(insert(root, &req).id, first.id);
    let rows = list(root, Json, limits, "").unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, first.id);
    let found = list(root, Json, limits, "关键词").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(restore(root, Json, &first.id).unwrap().0.input, req.input);
    req.options.indent = 4;
    let changed = insert(root, &req);
    assert_ne!(changed.id, first.id);
    delete(root, Json, &first.id).unwrap();
    assert_eq!(
        restore(root, Json, &changed.id).unwrap().0.options,
        req.options
    );
    assert!(restore(root, Json, &first.id).is_err());
    let off = Limits {
        enabled: false,
        ..limits
    };
    let text = request(Tool::Text, "abc");
    assert!(save(root, &text, &engine::run(&text).unwrap(), off)
        .unwrap()
        .is_none());
    assert!(list(root, Codec, limits, "").unwrap().is_empty());
    let encoded = insert(root, &text);
    clear(root, Json).unwrap();
    assert!(restore(root, Json, &second.id).is_err());
    assert_eq!(
        restore(root, Codec, &encoded.id).unwrap().0.input,
        text.input
    );
}

#[test]
fn prune_age_count_and_actual_body_capacity() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let limits = Limits::default();
    let req = request(Tool::Text, &"x".repeat(600_000));
    insert(root, &req);
    let mut changed = req.clone();
    changed.options.to = engine::Encoding::Base64;
    insert(root, &changed);
    let one_mib = Limits {
        max_mib: 1,
        ..limits
    };
    assert_eq!(list(root, Codec, one_mib, "").unwrap().len(), 2);
    let next = insert(root, &request(Tool::Text, &"y".repeat(600_000)));
    let rows = list(root, Codec, one_mib, "").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, next.id);
    insert(root, &request(Tool::Text, "keep"));
    prune(
        root,
        Codec,
        Limits {
            max_items: 1,
            ..limits
        },
    )
    .unwrap();
    assert!(restore(root, Codec, &next.id).is_err());
    let dir = directory(root, Codec).unwrap();
    let mut entries = read_index(&dir, Codec).unwrap();
    entries[0].record.timestamp_ms -= 91 * 86_400_000;
    commit(&dir, &entries, vec![]).unwrap();
    prune(root, Codec, limits).unwrap();
    assert!(list(root, Codec, limits, "").unwrap().is_empty());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn original_image_only_and_time_result_replay() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let dir = directory(root, Codec).unwrap();
    let mut req = request(Tool::Image, "");
    image::DynamicImage::new_rgba8(4, 4)
        .write_to(
            &mut io::Cursor::new(&mut req.bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    let encoded = insert(root, &req);
    let base64 = STANDARD.encode(&req.bytes);
    req.options.image_encode = false;
    req.input = format!("data:image/png;base64,{base64}");
    let decoded = insert(root, &req);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    assert!(!fs::read_to_string(dir.join(INDEX))
        .unwrap()
        .contains(&base64));
    delete(root, Codec, &encoded.id).unwrap();
    let (input, output) = restore(root, Codec, &decoded.id).unwrap();
    assert_eq!(input.input, req.input);
    assert_eq!(input.input.split_once(',').unwrap().1, base64);
    assert_eq!(output.image_bytes, req.bytes);
    let req = request(Tool::Time, "0");
    let time = Output {
        output: "1970-01-01 05:30:00 +05:30".into(),
        ..Default::default()
    };
    let row = save(root, &req, &time, Limits::default()).unwrap().unwrap();
    assert_eq!(restore(root, Codec, &row.id).unwrap().1.output, time.output);
}

#[test]
fn concurrent_writes_recovery_and_no_path_traversal() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    std::thread::scope(|scope| {
        for i in 0..8 {
            scope.spawn(move || insert(root, &request(Tool::Json, &i.to_string())));
        }
    });
    let dir = directory(root, Json).unwrap();
    let mut rows = read_index(&dir, Json).unwrap();
    assert_eq!(rows.len(), 8);
    let orphan = dir.join(format!("{}.tmp", id()));
    fs::write(&orphan, b"unfinished").unwrap();
    prune(root, Json, Limits::default()).unwrap();
    assert!(!orphan.exists());
    let sentinel = dir.parent().unwrap().join("other.bin");
    fs::write(&sentinel, b"other").unwrap();
    rows[0].body = "../other".into();
    fs::write(dir.join(INDEX), serde_json::to_vec(&rows).unwrap()).unwrap();
    assert!(list(root, Json, Limits::default(), "").is_err());
    assert!(delete(root, Json, &rows[0].record.id).is_err());
    clear(root, Json).unwrap();
    assert_eq!(fs::read(sentinel).unwrap(), b"other");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
fn generated_passwords_cannot_be_recorded_even_when_history_is_enabled() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let req = request(Tool::Password, "");
    let out = engine::run(&req).unwrap();
    assert!(!out.output.is_empty());
    assert!(save(root, &req, &out, Limits::default()).unwrap().is_none());
    assert!(!root.join("dev_toolbox").exists());
    assert!(!serde_json::to_string(&req.options)
        .unwrap()
        .contains("groups"));
}

#[test]
fn token_replays_and_deduplicates_without_copying_token_to_index() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let mut req = request(Tool::Token, "Bearer e30.eyJpZCI6MX0.");
    let first = insert(root, &req);
    req.options.indent = 4;
    assert_eq!(first.id, insert(root, &req).id);
    assert_eq!(first.summary, "JWT");
    let index = fs::read_to_string(directory(root, Codec).unwrap().join(INDEX)).unwrap();
    assert!(!index.contains("eyJpZCI6MX0"));
    let (recovered, out) = restore(root, Codec, &first.id).unwrap();
    assert_eq!(req.input, recovered.input);
    assert!(out.output.contains("\"id\": 1"));
    assert_eq!(
        list(root, Codec, Limits::default(), "JWT").unwrap().len(),
        1
    );
    delete(root, Codec, &first.id).unwrap();
    assert!(list(root, Codec, Limits::default(), "").unwrap().is_empty());
}

#[test]
fn qr_generation_and_scan_restore_text_and_exact_image_in_codec_history() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let mut req = request(Tool::Qr, "开发工具箱 2026");
    let generated = insert(root, &req);
    let (recovered, out) = restore(root, Codec, &generated.id).unwrap();
    assert_eq!(recovered.input, req.input);
    let expected = std::mem::take(&mut req.input);
    req.options.qr_generate = false;
    req.bytes = out.image_bytes;
    let scanned = insert(root, &req);
    assert_ne!(scanned.id, generated.id);
    let (recovered, out) = restore(root, Codec, &scanned.id).unwrap();
    assert_eq!(recovered.bytes, req.bytes);
    assert_eq!(out.output, expected);
    assert_eq!(
        list(root, Codec, Limits::default(), "开发").unwrap().len(),
        2
    );
    assert!(list(root, Json, Limits::default(), "").unwrap().is_empty());
}

#[test]
fn notes_pins_search_and_dedup_survive_legacy_indexes() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    for (category, req) in [
        (Json, request(Tool::Json, "{}")),
        (Codec, request(Tool::Calculator, "123*2")),
    ] {
        let limits = Limits::default();
        let rec = insert(root, &req);
        let dir = directory(root, category).unwrap();
        let legacy = fs::read_to_string(dir.join(INDEX)).unwrap();
        assert!(!legacy.contains("remark") && !legacy.contains("pinnedAtMs"));
        let later = if category == Json {
            request(Tool::Json, "[]")
        } else {
            request(Tool::Statistics, "统计")
        };
        let latest = insert(root, &later);
        change(
            root,
            category,
            Change::Remark(rec.id.clone(), "  工作 API 🚀  ".into()),
        )
        .unwrap();
        change(root, category, Change::Pin(rec.id.clone(), true)).unwrap();
        let matches = list(root, category, limits, " api ").unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, rec.id);
        assert_eq!(matches[0].timestamp_ms, rec.timestamp_ms);
        let pinned = matches[0].pinned_at_ms.unwrap();
        let rows = list(root, category, limits, "").unwrap();
        assert_eq!(rows[0].id, rec.id);
        assert_eq!(rows[1].id, latest.id);
        assert_eq!(restore(root, category, &rec.id).unwrap().0.input, req.input);
        let saved = insert(root, &req);
        assert_eq!(saved.id, rec.id);
        assert_eq!(saved.pinned_at_ms, Some(pinned));
        assert_eq!(saved.remark, "工作 API 🚀");
        assert_eq!(list(root, category, limits, "").unwrap().len(), 2);
        assert!(change(
            root,
            category,
            Change::Remark(rec.id.clone(), "字".repeat(257))
        )
        .is_err());
        assert_eq!(list(root, category, limits, "🚀").unwrap().len(), 1);
        change(root, category, Change::Remark(rec.id.clone(), "  ".into())).unwrap();
        change(root, category, Change::Pin(rec.id.clone(), false)).unwrap();
        assert!(list(root, category, limits, "工作").unwrap().is_empty());
        assert!(list(root, category, limits, "").unwrap()[0]
            .pinned_at_ms
            .is_none());
        change(root, category, Change::Delete(rec.id.clone())).unwrap();
        assert!(change(root, category, Change::Pin(rec.id, true)).is_err());
        change(root, category, Change::Pin(latest.id, true)).unwrap();
        change(root, category, Change::Clear).unwrap();
        assert!(list(root, category, limits, "").unwrap().is_empty());
    }
}

#[test]
fn note_matches_image_without_reading_binary_and_pins_do_not_extend_retention() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let mut req = request(Tool::Image, "");
    let mut data = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(8, 9)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    req.bytes = data.into_inner();
    let rec = insert(root, &req);
    change(
        root,
        Codec,
        Change::Remark(rec.id.clone(), "Logo 样本".into()),
    )
    .unwrap();
    change(root, Codec, Change::Pin(rec.id.clone(), true)).unwrap();
    assert_eq!(
        list(root, Codec, Limits::default(), "logo").unwrap()[0].id,
        rec.id
    );
    assert_eq!(restore(root, Codec, &rec.id).unwrap().0.bytes, req.bytes);
    let later = insert(root, &request(Tool::Text, "newer"));
    let limits = Limits {
        max_items: 1,
        ..Default::default()
    };
    assert_eq!(list(root, Codec, limits, "").unwrap()[0].id, later.id);
    assert!(restore(root, Codec, &rec.id).is_err());
}

#[test]
fn set_history_restores_both_inputs_and_operation() {
    let sandbox = Sandbox::new();
    let mut req = request(Tool::Sets, "北京 上海 上海");
    req.options.list.operation = engine::sets::Operation::LeftOnly;
    req.options.join_with = engine::JoinWith::Custom;
    req.delimiter = engine::sets::encode(" + ".into(), "[", "]", "北京 广州");
    let first = insert(&sandbox.0, &req);
    assert!(first.delimiter.is_empty());
    assert_eq!(first.id, insert(&sandbox.0, &req).id);
    req.delimiter = engine::sets::encode(" + ".into(), "[", "]", "上海");
    assert_ne!(first.id, insert(&sandbox.0, &req).id);
    let (restored, output) = restore(&sandbox.0, Codec, &first.id).unwrap();
    assert_eq!(restored.input, "北京 上海 上海");
    assert_eq!(engine::sets::decode(&restored.delimiter).3, "北京 广州");
    assert_eq!(output.output, "[上海]");
}

#[test]
fn different_custom_delimiters_replay_independently() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let mut req = request(Tool::Delimiter, "001 010");
    req.options.join_with = engine::JoinWith::Custom;
    req.delimiter = " / ".into();
    let first = insert(root, &req);
    change(root, Codec, Change::Remark(first.id.clone(), "IDs".into())).unwrap();
    req.delimiter = "🌟".into();
    let second = insert(root, &req);
    assert_ne!(first.id, second.id);
    assert_eq!(
        restore(root, Codec, &first.id).unwrap().1.output,
        "001 / 010"
    );
    assert_eq!(
        restore(root, Codec, &second.id).unwrap().1.output,
        "001🌟010"
    );
    req.delimiter = " / ".into();
    assert_eq!(insert(root, &req).remark, "IDs");
    assert_eq!(list(root, Codec, Limits::default(), "").unwrap().len(), 2);
}

fn response(status: u16, body: &str) -> Output {
    Output {
        http: Some(engine::HttpResponse {
            method: "POST".into(),
            host: "example.invalid:8080".into(),
            status,
            elapsed_ms: 42,
            body: body.into(),
        }),
        ..Default::default()
    }
}

#[test]
fn curl_snapshot_keeps_latest_response_and_replays_offline() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let limits = Limits::default();
    let req = request(
        Tool::Curl,
        "curl 'https://example.invalid:8080/orders?key=private-param' \\\r\n  -H 'Cookie: sid=private-cookie' -d 'note=☀'",
    );
    let cat = Category::Curl;
    let dir = directory(root, cat).unwrap();
    let first = save(root, &req, &response(200, "first"), limits)
        .unwrap()
        .unwrap();
    let old = body_path(&dir, &read_index(&dir, cat).unwrap()[0].body);
    change(root, cat, Change::Pin(first.id.clone(), true)).unwrap();
    change(root, cat, Change::Remark(first.id.clone(), "sample".into())).unwrap();

    let body = concat!(
        r#"{"id":184467440737095516161,"message":"private-reply","url":"https:\/\/example.invalid\/a"}"#,
        "\r\n"
    );
    let latest = save(root, &req, &response(404, body), limits)
        .unwrap()
        .unwrap();
    assert_eq!(latest.id, first.id);
    assert!(latest.pinned_at_ms.is_some());
    assert_eq!(latest.remark, "sample");
    assert_eq!(latest.summary, "POST example.invalid:8080 · HTTP 404");
    assert!(!old.exists());
    let index = fs::read_to_string(dir.join(INDEX)).unwrap();
    assert!(!index.contains("private-"));
    assert!(!index.contains("/orders"));
    let path = body_path(&dir, &read_index(&dir, cat).unwrap()[0].body);
    let plain = fs::read_to_string(&path).unwrap();
    assert!(plain.contains(&req.input));
    assert!(plain.ends_with(body));
    assert_eq!(latest.size_bytes, plain.len() as u64);
    for keyword in ["", "PRIVATE-PARAM", "private-reply", "sample"] {
        assert_eq!(list(root, cat, limits, keyword).unwrap().len(), 1);
    }
    assert!(list(root, Codec, limits, "").unwrap().is_empty());
    let (restored, output) = restore(root, cat, &latest.id).unwrap();
    assert_eq!(restored.input, req.input);
    let http = output.http.unwrap();
    assert_eq!((http.status, http.elapsed_ms), (404, 42));
    assert_eq!(http.body, body);
    assert!(output.output.contains("184467440737095516161"));
    assert!(output.output.contains(r#""https://example.invalid/a""#));
    assert!(output.output.contains('\n'));
    assert_eq!(fs::read_to_string(dir.join(INDEX)).unwrap(), index);

    delete(root, cat, &latest.id).unwrap();
    assert!(!path.exists());
    assert!(list(root, cat, limits, "").unwrap().is_empty());
}

#[test]
fn curl_limits_cover_the_response_and_invalid_snapshots_fail_closed() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let cat = Category::Curl;
    let limits = Limits {
        max_mib: 1,
        ..Default::default()
    };
    let req = request(Tool::Curl, "curl https://example.invalid/");
    let off = Limits {
        enabled: false,
        ..limits
    };
    assert!(save(root, &req, &response(204, ""), off).unwrap().is_none());
    assert!(save(root, &req, &Output::default(), limits).is_err());
    let initial = save(root, &req, &response(204, ""), limits)
        .unwrap()
        .unwrap();
    let oversized = response(200, &"X".repeat(1024 * 1024));
    assert!(save(root, &req, &oversized, limits).is_err());
    let (_, kept) = restore(root, cat, &initial.id).unwrap();
    assert_eq!(kept.http.unwrap().status, 204);

    let dir = directory(root, cat).unwrap();
    let path = body_path(&dir, &read_index(&dir, cat).unwrap()[0].body);
    fs::write(&path, vec![b'!'; initial.size_bytes as usize]).unwrap();
    assert!(restore(root, cat, &initial.id).is_err());
    clear(root, cat).unwrap();
    assert!(!path.exists());
}

#[test]
fn sync_clock_and_deletion_markers_distinguish_eviction_from_explicit_removal() {
    let sandbox = Sandbox::new();
    let root = &sandbox.0;
    let dir = directory(root, Json).unwrap();
    let first = insert(root, &request(Tool::Json, "1"));
    let second = insert(root, &request(Tool::Json, "2"));
    change(root, Json, Change::Remark(second.id.clone(), "note".into())).unwrap();
    let index = read_index(&dir, Json).unwrap();
    assert!(index[0].sync_modified_ms.unwrap() > second.timestamp_ms);
    assert_eq!(index[0].record.timestamp_ms, second.timestamp_ms);
    let markers = dir.with_extension("deleted");
    let limits = Limits {
        max_items: 1,
        ..Default::default()
    };
    prune(root, Json, limits).unwrap();
    assert!(!markers.exists());
    delete(root, Json, &second.id).unwrap();
    let third = insert(root, &request(Tool::Json, "2"));
    assert_ne!(third.id, second.id);
    clear(root, Json).unwrap();
    let ids: Vec<String> = serde_json::from_slice(&fs::read(markers).unwrap()).unwrap();
    assert!(!ids.contains(&first.id));
    assert_eq!(ids, vec![second.id, third.id]);
}
