//! The independent GPUI window owns presentation only. Its two inherited, anonymous pipes
//! are used exclusively for this one child. No vault data enters the settings RPC, a
//! launch argument, a log, or a temporary file. Existing secrets never go to the child.
use super::*;
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::atomic::{AtomicU32, AtomicUsize, Ordering},
};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

const SELECTION: &str = "请选择有效的密码条目。";
const WINDOW_ERROR: &str = "密码库窗口不可用，请关闭后重试。";
const STARTING: u32 = u32::MAX;
static PID: AtomicU32 = AtomicU32::new(0);
static WINDOW: AtomicUsize = AtomicUsize::new(0);

pub(super) struct Transfer {
    pub value: Zeroizing<String>,
    pub can_save: Box<dyn Fn(&str) -> bool + Send>,
    pub on_saved: Box<dyn FnOnce() + Send>,
}

fn owns(hwnd: HWND) -> bool {
    let pid = PID.load(Ordering::Acquire);
    if hwnd.is_null() || matches!(pid, 0 | STARTING) {
        return false;
    }
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
    owner == pid
}

pub(super) fn private_input_active() -> bool {
    PID.load(Ordering::Acquire) != 0 && owns(unsafe { GetForegroundWindow() })
}

pub(super) fn close() {
    let hwnd = WINDOW.load(Ordering::Acquire) as HWND;
    if owns(hwnd) {
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
    }
}

fn activate() {
    let hwnd = WINDOW.load(Ordering::Acquire) as HWND;
    if owns(hwnd) {
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}

struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        autotype::clear_target();
        WINDOW.store(0, Ordering::Release);
        PID.store(0, Ordering::Release);
    }
}

fn host() -> Result<std::sync::Arc<crate::runtime_wiring::P1RuntimeCoordinator>> {
    crate::personal::HOST
        .get()
        .and_then(std::sync::Weak::upgrade)
        .filter(|c| !c.personal_shutdown())
        .ok_or(WINDOW_ERROR)
}

pub(super) fn show(transfer: Option<Transfer>) -> bool {
    if PID
        .compare_exchange(0, STARTING, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        activate();
        if transfer.is_some()
            && let Ok(c) = host()
        {
            c.show_toast_best_effort("密码库已打开，请先关闭窗口再转存。");
        }
        return transfer.is_none();
    }
    autotype::capture_target();
    let guard = Reset;
    std::thread::Builder::new()
        .name("vault-host".into())
        .spawn(move || {
            let _guard = guard;
            if let Err(msg) = run(transfer)
                && let Ok(c) = host()
            {
                c.show_toast_best_effort(msg);
            }
        })
        .is_ok()
}

fn run(transfer: Option<Transfer>) -> Result<()> {
    let c = host()?;
    let style = crate::clipboard_ui_bridge::build_clipboard_appearance_payload(&c);
    let exe = std::env::current_exe()
        .map_err(|_| WINDOW_ERROR)?
        .with_file_name("Tools3000_GpuiHost.exe");
    let mut child = Command::new(exe)
        .arg("--standalone=vault")
        .arg(format!(
            "--lang={}",
            style["languageTag"].as_str().unwrap_or("zh-CN")
        ))
        .arg(format!(
            "--accent={}",
            style["accentColor"].as_str().unwrap_or("blue")
        ))
        .arg(if style["dark"] == true {
            "--dark"
        } else {
            "--light"
        })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| WINDOW_ERROR)?;
    drop(c);
    PID.store(child.id(), Ordering::Release);
    let mut session = Session {
        transfer,
        pending: None,
        archive: false,
    };
    let result = serve(
        &mut session,
        child.stdout.take().ok_or(WINDOW_ERROR)?,
        child.stdin.take().ok_or(WINDOW_ERROR)?,
    );
    drop(session);
    // EOF on the response pipe also tells the GPUI window to quit.
    let status = child.wait().map_err(|_| WINDOW_ERROR)?;
    if !status.success() {
        return Err(WINDOW_ERROR);
    }
    result
}

#[derive(Default, Deserialize)]
struct Request {
    #[serde(default)]
    op: String,
    #[serde(default)]
    hwnd: usize,
    #[serde(default)]
    ids: Vec<usize>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    totp: String,
    #[serde(default, rename = "clearTotp")]
    clear_totp: bool,
    #[serde(default)]
    folder: String,
    #[serde(default)]
    master: String,
    #[serde(default)]
    confirm: String,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.password.zeroize();
        self.totp.zeroize();
        self.master.zeroize();
        self.confirm.zeroize();
    }
}

fn serve(session: &mut Session, mut input: impl Read, mut output: impl Write) -> Result<()> {
    // Avoid retaining typed passwords in a buffered reader after processing a request.
    let mut chunk = Zeroizing::new(vec![0u8; 16 * 1024]);
    let mut line = Zeroizing::new(Vec::new());
    loop {
        let n = input.read(&mut chunk).map_err(|_| WINDOW_ERROR)?;
        if n == 0 {
            return Ok(());
        }
        for part in chunk[..n].split_inclusive(|b| *b == b'\n') {
            if line.len() + part.len() > 4 * 1024 * 1024 {
                return Err(WINDOW_ERROR);
            }
            line.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                continue;
            }
            let request = serde_json::from_slice::<Request>(&line);
            line.zeroize();
            let mut response = match request {
                Ok(mut req) => session.dispatch(&mut req),
                Err(_) => Err("窗口请求格式有误。"),
            }
            .unwrap_or_else(|msg| json!({"ok":false,"message":msg}));
            response["unlocked"] = json!(auth::require().is_ok());
            let mut frame = serde_json::to_vec(&response).map_err(|_| WINDOW_ERROR)?;
            frame.push(b'\n');
            output
                .write_all(&frame)
                .and_then(|_| output.flush())
                .map_err(|_| WINDOW_ERROR)?;
            if response["close"] == true {
                return Ok(());
            }
        }
        chunk[..n].zeroize();
    }
}

fn metadata(entries: &[Entry]) -> Value {
    Value::Array(
        entries
            .iter()
            .enumerate()
            .map(|(id, e)| {
                json!({
                    "id": id,
                    "name": e.description,
                    "category": e.category,
                    "username": e.username,
                    "hasTotp": !e.totp_encrypted.is_empty(),
                    "pinned": e.pinned,
                    "hidden": e.hidden,
                })
            })
            .collect(),
    )
}

fn listing(message: &str, transfer: bool) -> Result<Value> {
    read(|v| {
        Ok(
            json!({"ok":true,"rows":metadata(&v.index.entries),"transfer":transfer,"message":message}),
        )
    })
}

fn choose(hwnd: HWND, mode: &str) -> Result<Option<PathBuf>> {
    let c = host()?;
    let (title, filter) = match mode {
        "pickFolder" => ("选择加密备份目录", None),
        "restore" => ("恢复加密备份", Some(("Tools3000", "*.t3kvault"))),
        _ => ("导入密码文件", Some(("CSV / JSON", "*.csv;*.json;*.txt"))),
    };
    let filters = filter
        .into_iter()
        .map(|(label, pattern)| json!({"label":label,"pattern":pattern}))
        .collect::<Vec<_>>();
    let job = json!({
        "mode": if mode=="pickFolder"{"pick_folder"}else{"open_file"},
        "ownerHwnd":hwnd as usize,"title":title,"filters":filters,
        "dontAddToRecent":true,"dereferenceLinks":false,
    });
    let result = crate::rpc_domains::dispatch_p4_worker_job(
        c.registry(),
        c.data_dir(),
        crate::managed_registry::WorkerMode::ShellDialog,
        job,
    );
    if !owns(hwnd) {
        return Err(WINDOW_ERROR);
    }
    auth::require()?;
    if result["cancelled"] == true {
        return Ok(None);
    }
    let path = crate::clipboard_ui_bridge::parse_shell_dialog_selected_path(&result)
        .ok_or("未能打开文件选择器，请检查 Tools3000_Worker.exe。")?;
    Ok(Some(PathBuf::from(path)))
}

enum Pending {
    Import(Vec<import::Item>, String),
    Restore(PathBuf, Zeroizing<String>),
}
struct Session {
    transfer: Option<Transfer>,
    pending: Option<Pending>,
    archive: bool,
}

impl Session {
    fn dispatch(&mut self, req: &mut Request) -> Result<Value> {
        let c = host()?;
        if req.hwnd != 0 {
            if !owns(req.hwnd as HWND) {
                return Err(WINDOW_ERROR);
            }
            WINDOW.store(req.hwnd, Ordering::Release);
        }
        if auth::require().is_err()
            || !matches!(
                req.op.as_str(),
                "status" | "totpCodes" | "restoreConfirm" | "importConfirm"
            )
        {
            self.pending = None;
        }
        if auth::require().is_err() {
            self.archive = false;
        }
        let ok = || Ok(json!({"ok":true}));
        match req.op.as_str() {
            "init" => return listing("", self.transfer.is_some()),
            "status" => return ok(),
            "totpCodes" => {
                if auth::require().is_err() {
                    return Ok(json!({"ok":true,"codes":[]}));
                }
                return read(|v| {
                    let mut codes = Vec::new();
                    for (id, row) in v.index.entries.iter().enumerate() {
                        if let Ok(Some(raw_totp)) = totp_secret(row)
                            && let Ok(generated) = totp::generate_now(&raw_totp)
                        {
                            codes.push(json!({
                                "id": id,
                                "code": generated.code,
                                "remainingSecs": generated.remaining_secs,
                                "period": generated.period,
                            }));
                        }
                    }
                    Ok(json!({"ok":true,"codes":codes}))
                });
            }
            "cancel" => return ok(),
            "lock" => {
                auth::lock();
                self.archive = false;
                return Ok(json!({"ok":true,"message":"密码库已锁定。"}));
            }
            _ => {}
        }
        let hwnd = WINDOW.load(Ordering::Acquire) as HWND;
        if !owns(hwnd) {
            return Err(WINDOW_ERROR);
        }
        if self.transfer.is_some() && req.op != "save" {
            return Err(SELECTION);
        }
        let op = req.op.as_str();
        match op {
            "archive" => {
                self.archive = false;
                auth::authorize(hwnd, true)?;
                self.archive = true;
            }
            "configure" | "backup" | "pickFolder" | "disable" | "restore" | "restoreConfirm" => {
                auth::require()?;
                if !self.archive {
                    return Err(LOCKED);
                }
            }
            "importConfirm" => auth::require()?,
            "copy"
            | "copyTotp"
            | "typePassword"
            | "typeLogin"
            | "typeTotp"
            | "edit"
            | "save"
            | "hide"
            | "pin"
            | "delete"
            | "import" => auth::authorize(hwnd, false)?,
            _ => return Err(SELECTION),
        }
        if !owns(hwnd) || c.personal_shutdown() {
            auth::lock();
            return Err(WINDOW_ERROR);
        }
        auth::require()?;
        match op {
            "save" => {
                let index = match req.ids.as_slice() {
                    [] => None,
                    [i] if self.transfer.is_none() => Some(*i),
                    _ => return Err(SELECTION),
                };
                let value = self
                    .transfer
                    .as_ref()
                    .map_or(req.password.as_str(), |t| t.value.as_str());
                if self.transfer.as_ref().is_some_and(|t| !(t.can_save)(value)) {
                    return Err("原条目已变化或正在粘贴中，请关闭本窗口后重试。");
                }
                let msg = save(
                    index,
                    &req.name,
                    &req.category,
                    &req.username,
                    value,
                    &req.totp,
                    req.clear_totp,
                )?;
                if let Some(t) = self.transfer.take() {
                    let cleared = clipboard::clear_original(hwnd, &t.value);
                    (t.on_saved)();
                    if !cleared {
                        c.show_toast_best_effort(
                            "已保存，但无法检查系统剪贴板，请手动清空剪贴板。",
                        );
                    } else {
                        c.show_toast_best_effort(&msg);
                    }
                    return Ok(json!({"ok":true,"message":msg,"close":true}));
                }
                listing(&msg, false)
            }
            "copyTotp" => {
                let [i] = req.ids.as_slice() else {
                    return Err(SELECTION);
                };
                let rem = read(|v| {
                    v.current()?;
                    let row = v.index.entries.get(*i).ok_or(SELECTION)?;
                    let Some(raw_totp) = totp_secret(row)? else {
                        return Err("该条目未配置 2FA 验证码。");
                    };
                    let generated = totp::generate_now(&raw_totp)?;
                    let owner = c.bound_hwnd_raw() as HWND;
                    if owner.is_null() {
                        return Err(WINDOW_ERROR);
                    }
                    auth::require()?;
                    clipboard::copy(owner, &generated.code)?;
                    Ok(generated.remaining_secs)
                })?;
                c.show_toast_best_effort(&format!("2FA 验证码已复制（剩余 {rem} 秒）。"));
                Ok(json!({"ok":true,"close":true}))
            }
            "typePassword" | "typeLogin" | "typeTotp" => {
                let [i] = req.ids.as_slice() else {
                    return Err(SELECTION);
                };
                let vault_pid = PID.load(Ordering::Acquire);
                let toast = read(|v| {
                    v.current()?;
                    let row = v.index.entries.get(*i).ok_or(SELECTION)?;
                    match op {
                        "typeTotp" => {
                            let Some(raw_totp) = totp_secret(row)? else {
                                return Err("该条目未配置 2FA 验证码。");
                            };
                            let generated = totp::generate_now(&raw_totp)?;
                            auth::require()?;
                            autotype::send_to_captured(
                                hwnd,
                                vault_pid,
                                &[autotype::Segment::Text(&generated.code)],
                            )?;
                            Ok("已安全键入 2FA 验证码。")
                        }
                        "typeLogin" => {
                            if row.username.trim().is_empty() {
                                return Err("该条目未填写账号，请先编辑补充或改用「键入密码」。");
                            }
                            let text = secret(row)?;
                            if tag(&v.index.match_key, &text) != row.match_tag {
                                return Err(INVALID);
                            }
                            auth::require()?;
                            autotype::send_to_captured(
                                hwnd,
                                vault_pid,
                                &[
                                    autotype::Segment::Text(&row.username),
                                    autotype::Segment::Tab,
                                    autotype::Segment::Text(&text),
                                ],
                            )?;
                            Ok("已安全键入账号与密码。")
                        }
                        _ => {
                            let text = secret(row)?;
                            if tag(&v.index.match_key, &text) != row.match_tag {
                                return Err(INVALID);
                            }
                            auth::require()?;
                            autotype::send_to_captured(
                                hwnd,
                                vault_pid,
                                &[autotype::Segment::Text(&text)],
                            )?;
                            Ok("已安全键入密码。")
                        }
                    }
                });
                match toast {
                    Ok(msg) => {
                        c.show_toast_best_effort(msg);
                        Ok(json!({"ok":true,"close":true}))
                    }
                    Err(err) => {
                        unsafe {
                            ShowWindowAsync(hwnd, SW_SHOW);
                            SetForegroundWindow(hwnd);
                        }
                        Err(err)
                    }
                }
            }
            "copy" | "edit" | "hide" | "pin" | "delete" => {
                let Some(&i) = req.ids.first() else {
                    return Err(SELECTION);
                };
                if op != "delete" && req.ids.len() != 1 {
                    return Err(SELECTION);
                }
                read(|v| {
                    v.current()?;
                    let row = v.index.entries.get(i).ok_or(SELECTION)?;
                    if op == "copy" {
                        let owner = c.bound_hwnd_raw() as HWND;
                        if owner.is_null() {
                            return Err(WINDOW_ERROR);
                        }
                        let text = secret(row)?;
                        if tag(&v.index.match_key, &text) != row.match_tag {
                            return Err(INVALID);
                        }
                        auth::require()?;
                        clipboard::copy(owner, &text)?;
                    }
                    Ok(())
                })?;
                if op == "edit" {
                    return ok();
                }
                if op == "copy" {
                    c.show_toast_best_effort("密码已复制。请在 30 秒内粘贴。");
                    return Ok(json!({"ok":true,"close":true}));
                }
                let msg = change(|entries, _| {
                    if op == "delete" {
                        remove(entries, &req.ids)?;
                    } else {
                        let e = entries.get_mut(i).ok_or(SELECTION)?;
                        if op == "pin" {
                            e.hidden = false;
                            e.pinned = !e.pinned;
                        } else {
                            e.pinned = false;
                            e.hidden = !e.hidden;
                        }
                    }
                    Ok("已保存。".into())
                })?;
                listing(&msg, false)
            }
            "import" => {
                let Some(path) = choose(hwnd, op)? else {
                    return ok();
                };
                if !valid_label(&req.category, 64) {
                    return Err(BAD_ENTRY);
                }
                let items = import::load(&path)?;
                let prompt = import::preview(&items, &req.category)?;
                self.pending = Some(Pending::Import(items, req.category.clone()));
                Ok(json!({"ok":true,"prompt":prompt}))
            }
            "importConfirm" => {
                let Some(Pending::Import(items, cat)) = self.pending.take() else {
                    return Err(SELECTION);
                };
                listing(&import::merge(items, &cat, false)?, false)
            }
            "archive" => read(|v| {
                Ok(json!({
                    "ok":true, "folder":archive::folder(v),
                    "backupEnabled":v.dir.join(archive::CONFIG).is_file(),
                }))
            }),
            "pickFolder" => {
                let Some(path) = choose(hwnd, op)? else {
                    return ok();
                };
                Ok(json!({"ok":true,"folder":path.to_string_lossy()}))
            }
            "configure" | "backup" | "disable" => {
                if op == "configure" && req.master != req.confirm {
                    return Err("两次主密码不一致。");
                }
                let path = PathBuf::from(req.folder.trim());
                let _guard = WRITER.lock().map_err(|_| INVALID)?;
                read(|v| {
                    match op {
                        "disable" => archive::disable(v),
                        "configure" => archive::snapshot(v, Some((&path, &req.master))),
                        _ => archive::snapshot(v, None),
                    }?;
                    Ok(
                        json!({"ok":true,"folder":archive::folder(v),"backupEnabled":op!="disable",
                        "message":if op=="disable"{"自动备份已停用。"}else{"加密备份已保存。"}}),
                    )
                })
            }
            "restore" => {
                if req.master.is_empty() {
                    return Err("请先填写备份主密码。");
                }
                let Some(path) = choose(hwnd, op)? else {
                    return ok();
                };
                self.pending = Some(Pending::Restore(
                    path,
                    Zeroizing::new(std::mem::take(&mut req.master)),
                ));
                Ok(json!({"ok":true,"prompt":"确认从所选备份合并条目？不会覆盖现有记录。"}))
            }
            "restoreConfirm" => {
                let Some(Pending::Restore(path, pw)) = self.pending.take() else {
                    return Err(SELECTION);
                };
                listing(&archive::restore(&path, &pw)?, false)
            }
            _ => Err(SELECTION),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_only_receives_public_metadata_and_stable_store_indices() {
        let row = Entry {
            description: "示例".into(),
            category: "分类".into(),
            username: "user@example.com".into(),
            totp_encrypted: "dpapi:v1:NOT_PUBLIC".into(),
            pinned: true,
            hidden: false,
            encrypted: "NOT_PUBLIC".into(),
            match_tag: "NOT_PUBLIC".into(),
        };
        assert_eq!(
            metadata(&[row]),
            json!([{
                "id":0,
                "name":"示例",
                "category":"分类",
                "username":"user@example.com",
                "hasTotp":true,
                "pinned":true,
                "hidden":false
            }])
        );
    }

    #[test]
    fn window_parses_optional_fields_and_rejects_negative_indices() {
        let req: Request = serde_json::from_str(r#"{"op":"edit","ids":[0]}"#).unwrap();
        assert_eq!(req.ids, vec![0]);
        assert!(req.password.is_empty());
        assert!(serde_json::from_str::<Request>(r#"{"op":"delete","ids":[-1]}"#).is_err());
    }
}
