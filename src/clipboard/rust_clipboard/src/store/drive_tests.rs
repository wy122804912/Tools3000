use super::*;

fn local(tag: &str) -> (PathBuf, ClipboardStore) {
    let dir = std::env::temp_dir().join(format!(
        "drive-{}-{}-{}",
        std::process::id(),
        tag,
        now_epoch_ms()
    ));
    let mut store = ClipboardStore::open_with_dedup(dir.clone(), true);
    store.set_trash_policy(7, 100);
    (dir, store)
}

fn add(store: &mut ClipboardStore, text: &str) -> u64 {
    store.add_item(0, text, "", 0, 0, "", "Editor", 0, 100, 0, "", "")
}

#[test]
fn metadata_pin_note_deletion_and_restore() {
    let (ad, mut a) = local("a");
    let (bd, b) = local("b");
    let id = add(&mut a, "drive data");
    assert_eq!(a.drive_deleted().unwrap(), "[]");
    assert_eq!(b.drive_deleted().unwrap(), "[]");
    a.toggle_pin(id);
    a.set_item_note(id, "提醒");
    let idx = a.drive_index().unwrap();
    assert!(!idx.contains("drive data") && !idx.contains("提醒") && idx.contains("noteHash"));
    let upload = a.drive_export(id).unwrap();
    let remote = b.drive_apply(&upload, "另一台", false, true).unwrap();
    let value = b.get_item_json(remote).unwrap();
    assert!(
        value.contains("☁ 另一台") && value.contains("提醒") && value.contains(r#""pinned":true"#)
    );
    a.toggle_pin(id);
    a.set_item_note(id, "");
    let unpin = a.drive_export(id).unwrap();
    assert_eq!(b.drive_apply(&unpin, "设备", false, false).unwrap(), remote);
    assert!(b.drive_index().unwrap().contains(r#""pinned":true"#));
    assert_eq!(b.drive_apply(&unpin, "设备", false, true).unwrap(), remote);
    assert!(b.drive_index().unwrap().contains(r#""pinned":false"#));
    assert!(!b.get_item_json(remote).unwrap().contains("提醒"));
    a.delete_item(id);
    assert!(a.drive_export(id).is_none());
    assert_eq!(a.drive_index().unwrap(), "[]");
    let deleted = a.drive_deleted().unwrap();
    let event = &deleted[1..deleted.len() - 1];
    assert_eq!(b.drive_apply(event, "", true, true).unwrap(), remote);
    assert_eq!(b.drive_deleted().unwrap(), "[]");
    assert_eq!(a.drive_deleted().unwrap(), "[]");
    assert_eq!(b.drive_apply(event, "", true, true).unwrap(), 0);
    assert_eq!(b.drive_index().unwrap(), "[]");
    drop(b);
    let mut reopened = ClipboardStore::open(bd.clone());
    assert_eq!(reopened.restore_trash_items(&[remote]), 1);
    assert!(reopened
        .drive_export(remote)
        .unwrap()
        .contains("drive data"));
    fs::remove_dir_all(ad).unwrap();
    fs::remove_dir_all(bd).unwrap();
}

#[test]
fn password_paths_hidden_and_no_echo_of_expiry() {
    extern "C" fn protected(ptr: *const c_char, n: usize) -> i32 {
        i32::from(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), n) } == b"protected")
    }
    let (dir, mut s) = local("password");
    s.drive_deleted();
    let id = add(&mut s, "protected");
    let payload = s.drive_export(id).unwrap();
    s.set_password_filter(Some(protected));
    assert!(s.drive_export(id).is_none());
    assert_eq!(s.drive_apply(&payload, "pc", false, true).unwrap(), 0);
    let path = s.add_item(
        2,
        "D:\\internal.txt",
        "",
        0,
        0,
        "",
        "Files",
        0,
        100,
        0,
        "",
        "",
    );
    assert!(s.drive_export(path).is_none());
    assert_eq!(s.drive_index().unwrap(), "[]");
    s.set_password_filter(None);
    s.delete_item(id);
    s.set_password_filter(Some(protected));
    assert!(!s.query_trash_json("", 0, 100).contains("protected"));
    assert_eq!(s.restore_trash_items(&[id]), 0);
    s.drive_deleted();
    for i in 0..25 {
        add(&mut s, &format!("sample-{i}"));
    }
    assert!(s.prune(20, 0) > 0);
    assert_eq!(s.drive_deleted().unwrap(), "[]");
    s.clear_history(false);
    let events = parse_json(&s.drive_deleted().unwrap()).unwrap();
    assert_eq!(events.as_array().unwrap().len(), 20);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn roundtrip_rich_text_and_image() {
    let (ad, mut a) = local("rich");
    let (bd, b) = local("dest");
    let files = blobs_dir(&ad);
    fs::write(files.join("sample.html"), "<b>hello</b>").unwrap();
    fs::write(files.join("sample.rtf"), "{sample}").unwrap();
    let id = a.add_item(
        0,
        "hello",
        "",
        0,
        0,
        "",
        "Editor",
        0,
        100,
        0,
        "sample.html",
        "sample.rtf",
    );
    let msg = a.drive_export(id).unwrap();
    assert!(msg.contains("htmlBase64") && msg.contains("rtfBase64"));
    let new_id = b.drive_apply(&msg, "", false, true).unwrap();
    let value = b.drive_export(new_id).unwrap();
    assert!(value.contains("htmlBase64") && value.contains("rtfBase64"));
    assert!(b
        .drive_apply(&msg.replace("hello", "wrong"), "", false, true)
        .is_err());
    let bytes = b"sample image";
    fs::write(files.join("img.png"), bytes).unwrap();
    let img = a.add_item(
        1,
        "Image",
        "img.png",
        2,
        2,
        &fnv1a_128_hex(bytes),
        "Editor",
        bytes.len() as u64,
        100,
        0,
        "",
        "",
    );
    let payload = a.drive_export(img).unwrap();
    let to = b.drive_apply(&payload, "A", false, true).unwrap();
    assert!(b.drive_export(to).unwrap().contains(&base64_encode(bytes)));
    fs::remove_dir_all(ad).unwrap();
    fs::remove_dir_all(bd).unwrap();
}
