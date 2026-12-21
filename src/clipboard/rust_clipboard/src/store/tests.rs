use super::*;
use std::env;

fn make_temp_dir(tag: &str) -> PathBuf {
    let p = env::temp_dir().join(format!("t3k_clip_test_{}_{}", tag, now_epoch_ms()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn password_filter_hides_matches_from_queries_counts_and_mutations_without_deleting() {
    extern "C" fn matches(data: *const c_char, len: usize) -> i32 {
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) };
        i32::from(bytes == " 演示AbC ".as_bytes() || bytes == b"#AB34EF")
    }

    let dir = make_temp_dir("filter");
    let mut store = ClipboardStore::open_with_dedup(dir.clone(), false);
    let mut add = |s| store.add_item(0, s, "", 0, 0, "", "", 0, 50, 0, "", "");
    let visible = add("first");
    let source = add(" 演示AbC ");
    let same = add(" 演示AbC ");
    let second = add("second");
    let color = add("#AB34EF");
    assert!(store.create_group("group").is_some());
    assert_eq!(store.set_items_group(&[visible, source], "grp_1"), 2);
    assert_eq!(store.toggle_pin(source), Some(true));
    let path = crate::storage::snapshot_path(&dir);
    let before = fs::read(&path).unwrap();
    store.set_password_filter(Some(matches));
    let page = store.query_json_with_options("", "all", "", 1, 0, true);
    assert_eq!(extract_item_ids_in_order(&page), vec![second]);
    assert!(page.contains(r#""total":2,"matched":2,"pinnedCount":0,"hiddenPinnedCount":0"#));
    let next = store.query_json("", "all", "", 1, 1);
    assert_eq!(extract_item_ids_in_order(&next), vec![visible]);
    assert!(store.list_groups_json().contains(r#""count":1"#));
    assert!(store.stats_json().contains(r#""totalCount":2"#));
    for (query, kind) in [("演示", "all"), ("", "pinned"), ("", "color")] {
        assert!(store
            .query_json(query, kind, "", 50, 0)
            .contains(r#""matched":0"#));
    }
    for id in [source, same, color] {
        assert!(store.get_item_json(id).is_none());
        assert!(!store.touch_item(id, 0));
        assert!(!store.update_item_text(id, "edit"));
        assert!(store.toggle_pin(id).is_none());
        assert!(!store.delete_item(id));
    }
    assert_eq!(store.delete_items_batch(&[source, same, color], false), 0);
    assert_eq!(store.set_items_group(&[source], ""), 0);
    for value in [" 演示AbC ", "#AB34EF"] {
        assert!(!store.update_item_text(visible, value));
        let added = store.add_item(0, value, "", 0, 0, "", "", 0, 50, 0, "", "");
        assert_eq!(added, 0);
    }
    assert_eq!(before, fs::read(&path).unwrap());
    for value in ["演示AbC", " 演示abc ", "#ab34ef"] {
        let added = store.add_item(0, value, "", 0, 0, "", "", 0, 50, 0, "", "");
        assert_ne!(added, 0);
    }
    assert_eq!(store.remove_protected_source(source, " 演示AbC "), 1);
    store.set_password_filter(None);
    assert!(store.get_item_json(source).is_none());
    assert!(store.get_item_json(same).is_some());
    assert!(store.get_item_json(color).is_some());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn password_filter_protects_backup_export_and_restore() {
    extern "C" fn matches(data: *const c_char, len: usize) -> i32 {
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) };
        i32::from(bytes == b"hidden fixture" || bytes == b"#AB34EF")
    }
    let dir = make_temp_dir("filter_backup");
    let mut source = ClipboardStore::open_with_dedup(dir.join("source"), false);
    for text in ["public fixture", "hidden fixture", "#AB34EF"] {
        assert_ne!(source.add_item(0, text, "", 0, 0, "", "", 0, 50, 0, "", ""), 0);
    }
    let prior = source.export_filtered_json(true, true, false, false, 0, 0, 50);
    assert!(prior.contains("hidden fixture") && prior.contains("#AB34EF"));
    source.set_password_filter(Some(matches));
    let filtered = source.export_filtered_json(true, true, false, false, 0, 0, 50);
    assert!(filtered.contains("public fixture"));
    assert!(!filtered.contains("hidden fixture") && !filtered.contains("#AB34EF"));

    let mut restored = ClipboardStore::open_with_options(dir.join("restored"), true, Some(matches));
    assert_eq!(restored.import_filtered_json(&prior, true, true, false, false).unwrap(), 1);
    restored.set_password_filter(None);
    let all = restored.query_json("", "all", "", 50, 0);
    assert!(all.contains("public fixture"));
    assert!(!all.contains("hidden fixture") && !all.contains("#AB34EF"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn password_filter_checks_both_input_and_utf8_truncation_before_insertion_or_edit() {
    extern "C" fn matches(data: *const c_char, len: usize) -> i32 {
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) };
        i32::from(
            (len == MAX_TEXT_BYTES - 1 && bytes[0] == b'a')
                || (len > MAX_TEXT_BYTES && bytes[0] == b'b'),
        )
    }
    let dir = make_temp_dir("filter_long");
    let mut store = ClipboardStore::open_with_options(dir.clone(), true, Some(matches));
    let visible = store.add_item(0, "visible", "", 0, 0, "", "", 0, 50, 0, "", "");
    for prefix in ["a", "b"] {
        let value = prefix.repeat(MAX_TEXT_BYTES - 1) + "文";
        assert!(!store.update_item_text(visible, &value));
        let added = store.add_item(0, &value, "", 0, 0, "", "", 0, 50, 0, "", "");
        assert_eq!(added, 0);
    }
    assert!(store.get_item_json(visible).unwrap().contains("visible"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn password_filter_ffi_refreshes_before_open_and_on_repeated_registration() {
    use crate::ffi::*;
    use std::ffi::CString;
    static SHOULD_HIDE: AtomicBool = AtomicBool::new(true);
    extern "C" fn matches(data: *const c_char, len: usize) -> i32 {
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) };
        i32::from(SHOULD_HIDE.load(Ordering::Acquire) && bytes == b"one\r\ntwo")
    }

    let dir = make_temp_dir("filter_ffi");
    let path = CString::new(dir.to_str().unwrap()).unwrap();
    let mut store = ClipboardStore::open_with_dedup(dir.clone(), false);
    let hidden = store.add_item(0, "one\r\ntwo", "", 0, 0, "", "", 0, 50, 0, "", "");
    let visible = store.add_item(0, "one\ntwo", "", 0, 0, "", "", 0, 50, 0, "", "");
    drop(store);
    // 换行归一化的去重指纹相同，但原始字节不同，禁止合并可见项与隐藏项。
    t3k_clip_set_password_filter(Some(matches));
    assert_eq!(unsafe { t3k_clip_init(path.as_ptr()) }, 1);
    assert!(t3k_clip_get_item_json(hidden).is_null());
    let item = t3k_clip_get_item_json(visible);
    assert!(!item.is_null());
    unsafe { t3k_clip_free_string(item) };
    SHOULD_HIDE.store(false, Ordering::Release);
    t3k_clip_set_password_filter(Some(matches));
    let restored = t3k_clip_get_item_json(hidden);
    assert!(!restored.is_null());
    unsafe { t3k_clip_free_string(restored) };
    t3k_clip_set_password_filter(None);
    t3k_clip_shutdown();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn protected_source_checks_kind_and_exact_text_then_commits_only_one_record() {
    let dir = make_temp_dir("protect_source");
    let mut store = ClipboardStore::open_with_dedup(dir.clone(), false);
    let text = "  protected fixture Ω  ";
    let id = store.add_item(0, text, "", 0, 0, "", "", 0, 50, 0, "one.htm", "shared.rtf");
    let keep = store.add_item(0, "unrelated", "", 0, 0, "", "", 0, 50, 0, "", "SHARED.RTF");
    let color = store.add_item(0, "#AB34EF", "", 0, 0, "", "", 0, 50, 0, "", "");
    assert_eq!(store.toggle_pin(id), Some(true));
    let blobs = blobs_dir(&dir);
    for name in ["one.htm", "shared.rtf", "unrelated.html"] {
        fs::write(blobs.join(name), b"test").unwrap();
    }
    let primary = crate::storage::snapshot_path(&dir);
    let backup = dir.join("history.t3k.bak");
    let old = fs::read(&primary).unwrap();
    fs::copy(&primary, &backup).unwrap();
    for (key, input) in [
        (id, ""),
        (0, text),
        (id, text.trim()),
        (keep, text),
        (color, "#AB34EF"),
    ] {
        assert_eq!(store.remove_protected_source(key, input), 0);
    }
    assert_eq!(fs::read(&primary).unwrap(), old);
    assert_eq!(store.remove_protected_source(id, text), 1);
    assert!(!store.is_pending_durable_sync());
    assert_eq!(store.remove_protected_source(id, text), 0);
    assert!(!backup.exists());
    assert!(!blobs.join("one.htm").exists());
    assert!(blobs.join("shared.rtf").exists());
    assert!(blobs.join("unrelated.html").exists());
    let bytes = fs::read(&primary).unwrap();
    assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()));
    let reopened = ClipboardStore::open_with_dedup(dir.clone(), false);
    assert!(reopened.get_item_json(id).is_none());
    assert!(reopened.get_item_json(keep).is_some());
    assert!(reopened.get_item_json(color).is_some());
    fs::write(&primary, b"simulate damaged primary").unwrap();
    assert!(load_snapshot(&dir).entries.is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn protected_source_failed_commit_preserves_memory_snapshot_and_blobs() {
    let dir = make_temp_dir("protect_rollback");
    let mut store = ClipboardStore::open_with_dedup(dir.clone(), false);
    let id = store.add_item(0, "sample", "", 0, 0, "", "", 0, 50, 0, "sample.html", "");
    let blob = blobs_dir(&dir).join("sample.html");
    fs::write(&blob, b"fixture").unwrap();
    let before = store.get_item_json(id).unwrap();
    let primary = crate::storage::snapshot_path(&dir);
    let old = fs::read(&primary).unwrap();
    for name in ["history.t3k.tmp", "history.t3k.bak"] {
        let blocker = dir.join(name);
        fs::create_dir(&blocker).unwrap();
        assert_eq!(store.remove_protected_source(id, "sample"), 0);
        assert_eq!(store.get_item_json(id).unwrap(), before);
        assert!(store.is_pending_durable_sync());
        assert_eq!(fs::read(&primary).unwrap(), old);
        assert!(blob.exists());
        fs::remove_dir(blocker).unwrap();
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // 阻止 MOVEFILE_REPLACE_EXISTING，验证临时文件已刷盘但原子覆盖失败的回滚。
        let _guard = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&primary)
            .unwrap();
        assert_eq!(store.remove_protected_source(id, "sample"), 0);
        assert_eq!(store.get_item_json(id).unwrap(), before);
        assert_eq!(fs::read(&primary).unwrap(), old);
        assert!(!dir.join("history.t3k.tmp").exists());
        assert!(blob.exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn protected_source_handles_backup_only_and_reports_attachment_failure() {
    let dir = make_temp_dir("protect_recovery");
    let mut store = ClipboardStore::open_with_dedup(dir.clone(), false);
    let id = store.add_item(0, "sample", "", 0, 0, "", "", 0, 50, 0, "x.htm", "ok.rtf");
    let keep = store.add_item(0, "sample", "", 0, 0, "", "", 0, 50, 0, "", "");
    let primary = crate::storage::snapshot_path(&dir);
    let backup = dir.join("history.t3k.bak");
    fs::rename(&primary, &backup).unwrap();
    let mut reopened = ClipboardStore::open_with_dedup(dir.clone(), false);
    let blobs = blobs_dir(&dir);
    fs::create_dir(blobs.join("x.htm")).unwrap();
    fs::write(blobs.join("ok.rtf"), b"fixture").unwrap();
    assert_eq!(reopened.remove_protected_source(id, "sample"), -1);
    assert!(!backup.exists());
    assert!(!blobs.join("ok.rtf").exists());
    assert!(blobs.join("x.htm").is_dir());
    let snapshot = load_snapshot(&dir);
    assert_eq!(snapshot.entries.len(), 1);
    assert_eq!(snapshot.entries[0].id, keep);
    fs::remove_dir_all(dir).unwrap();
}

fn extract_item_ids_in_order(query_json: &str) -> Vec<u64> {
    let mut ids = Vec::new();
    let needle = "\"id\":";
    let mut rest = query_json;
    while let Some(idx) = rest.find(needle) {
        let after = &rest[idx + needle.len()..];
        let end = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        if let Ok(id) = after[..end].parse::<u64>() {
            ids.push(id);
        }
        rest = &after[end..];
    }
    ids
}

#[test]
fn reverse_touch_batch_preserves_original_relative_order_at_top() {
    // Discussion #226 防回退：批量粘贴开启 promoteOnPaste 时按逆序调用 touch_item(id, 0)，
    // 即使全部落在同一微秒内，单调 updated_ms 也必须保证批量选中条目浮顶后保持原有相对顺序！
    let dir = make_temp_dir("batch_promote_reverse_order");
    let mut store = ClipboardStore::open_with_dedup(dir.clone(), true);

    let id_a = store.add_item(0, "Alpha", "", 0, 0, "", "edge.exe", 0, 50, 30, "", "");
    let id_b = store.add_item(0, "Bravo", "", 0, 0, "", "edge.exe", 0, 50, 30, "", "");
    let id_c = store.add_item(0, "Charlie", "", 0, 0, "", "edge.exe", 0, 50, 30, "", "");
    let id_d = store.add_item(0, "Delta", "", 0, 0, "", "edge.exe", 0, 50, 30, "", "");
    let id_e = store.add_item(0, "Echo", "", 0, 0, "", "edge.exe", 0, 50, 30, "", "");

    // 模拟用户多选了 [Alpha, Charlie, Echo] 并批量粘贴，调用方按逆序 [Echo, Charlie, Alpha] 依次 touch
    let selected_in_order = [id_a, id_c, id_e];
    for &id in selected_in_order.iter().rev() {
        assert!(store.touch_item(id, 0), "touch_item({}) should succeed", id);
    }

    let q = store.query_json("", "all", "", 10, 0);
    let parsed = parse_json(&q).unwrap();
    let items = parsed.get("items").and_then(|v| v.as_array()).unwrap();
    let got_ids: Vec<u64> = items
        .iter()
        .filter_map(|it| it.get("id").and_then(|v| v.as_u64()))
        .collect();
    assert_eq!(got_ids, vec![id_a, id_c, id_e, id_d, id_b]);

    let _ = fs::remove_dir_all(&dir);
}
