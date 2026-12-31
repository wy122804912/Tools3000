//! Native window on a dedicated thread. WM_COMMAND is queued so modal loops never
//! re-enter a Rust mutable borrow. No item data or secrets are passed over IPC.
use super::*;
use std::{
    ptr::{null, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{EM_EMPTYUNDOBUFFER, EM_SETLIMITTEXT},
            Input::KeyboardAndMouse::{
                EnableWindow, GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_DELETE, VK_ESCAPE,
                VK_RETURN,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

static WINDOW: AtomicUsize = AtomicUsize::new(0);
const STARTING: usize = usize::MAX;
const ACTION: u32 = WM_APP + 30;
const CLOSE: u32 = WM_APP + 31;
const SEARCH: i32 = 101;
const FILTER: i32 = 102;
const LIST: i32 = 103;
const ADD: i32 = 104;
const EDIT: i32 = 105;
const PIN: i32 = 106;
const HIDE: i32 = 107;
const DELETE: i32 = 108;
const COPY: i32 = 109;
const LOCK: i32 = 110;
const IMPORT: i32 = 111;
const ARCHIVE: i32 = 112;
const STATUS: i32 = 120;
const TITLE: i32 = 121;
const NAME: i32 = 130;
const CAT: i32 = 131;
const PASS: i32 = 132;
const SAVE: i32 = 133;
const CANCEL: i32 = 134;
const DIR: i32 = 140;
const MASTER: i32 = 141;
const CONFIRM: i32 = 142;
const CONFIGURE: i32 = 143;
const BACKUP: i32 = 144;
const RESTORE: i32 = 145;
const DISABLE: i32 = 146;
const END: i32 = 147;
const PICK_DIR: i32 = 148;
const LABEL_NAME: i32 = 150;
const LABEL_CAT: i32 = 151;
const LABEL_PASS: i32 = 152;
const LABEL_DIR: i32 = 153;
const LABEL_MASTER: i32 = 154;
const LABEL_CONFIRM: i32 = 155;
const HELP: i32 = 156;
const SELECTION: &str = "请先选择一个条目。";
const WINDOW_ERROR: &str = "无法初始化密码库窗口。";
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub(super) struct Transfer {
    pub value: Zeroizing<String>,
    pub can_save: Box<dyn Fn(&str) -> bool + Send>,
    pub on_saved: Box<dyn FnOnce() + Send>,
}
pub(super) fn private_input_active() -> bool {
    let current = WINDOW.load(Ordering::Acquire);
    current != 0 && current != STARTING && unsafe { GetForegroundWindow() } as usize == current
}
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        WINDOW.store(0, Ordering::Release);
    }
}
pub(super) fn show(transfer: Option<Transfer>) -> bool {
    if let Err(existing) = WINDOW.compare_exchange(0, STARTING, Ordering::AcqRel, Ordering::Acquire)
    {
        if existing != STARTING {
            unsafe {
                ShowWindow(existing as HWND, SW_RESTORE);
                SetForegroundWindow(existing as HWND);
            }
        }
        return transfer.is_none();
    }
    let guard = Reset;
    std::thread::Builder::new()
        .name("password-vault".into())
        .spawn(move || {
            let _guard = guard;
            if let Err(reason) = run(transfer) {
                unsafe {
                    MessageBoxW(
                        null_mut(),
                        wide(reason).as_ptr(),
                        w!("Tools3000 · 密码库"),
                        MB_ICONERROR,
                    );
                }
            }
        })
        .is_ok()
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                PostMessageW(hwnd, ACTION, wp, lp);
                0
            }
            WM_CLOSE => {
                PostMessageW(hwnd, CLOSE, 0, 0);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
struct Ui {
    hwnd: HWND,
    font: HFONT,
    dpi: i32,
    transfer: Option<Transfer>,
    editing: Option<usize>,
    filters: Vec<String>,
    last_query: String,
}
impl Drop for Ui {
    fn drop(&mut self) {
        self.wipe();
        unsafe {
            DestroyWindow(self.hwnd);
            DeleteObject(self.font);
        }
    }
}
fn run(transfer: Option<Transfer>) -> Result<()> {
    read(|_| Ok(()))?;
    unsafe {
        let module = GetModuleHandleW(null());
        let class = w!("Tools3000.Native.PasswordVault");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module,
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let dc = GetDC(null_mut());
        let dpi = GetDeviceCaps(dc, LOGPIXELSX as i32).max(96);
        ReleaseDC(null_mut(), dc);
        let width = 770 * dpi / 96;
        let height = 574 * dpi / 96;
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class,
            w!("Tools3000 · 密码库"),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
            width,
            height,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if hwnd.is_null() {
            return Err(WINDOW_ERROR);
        }
        let font = CreateFontW(
            -15 * dpi / 96,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            w!("Microsoft YaHei UI"),
        );
        let mut ui = Ui {
            hwnd,
            font,
            dpi,
            transfer,
            editing: None,
            filters: Vec::new(),
            last_query: String::new(),
        };
        ui.create()?;
        WINDOW.store(hwnd as usize, Ordering::Release);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        if ui.transfer.is_some() {
            ui.edit(None)?
        } else {
            ui.browse(true)?
        }
        SetTimer(hwnd, 1, 1000, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.hwnd == hwnd && msg.message == CLOSE {
                break;
            }
            if msg.hwnd == hwnd && msg.message == WM_TIMER {
                if auth::require().is_err() && (ui.visible(DIR) || ui.editing.is_some()) {
                    ui.browse(false)?;
                    ui.status("验证已过期。");
                }
                continue;
            }
            let action = if msg.hwnd == hwnd && msg.message == ACTION {
                Some(((msg.wParam & 65535) as i32, (msg.wParam >> 16) as u32))
            } else if msg.message == WM_KEYDOWN {
                let key = msg.wParam as u16;
                if key == VK_ESCAPE {
                    if ui.visible(LIST) || ui.transfer.is_some() {
                        break;
                    }
                    ui.browse(false)?;
                    continue;
                }
                if GetFocus() == ui.child(LIST) && key == 65 && GetKeyState(VK_CONTROL as i32) < 0 {
                    ui.send(LIST, LB_SETSEL, 1, -1);
                    ui.buttons();
                    continue;
                }
                if GetFocus() == ui.child(LIST) && key == VK_DELETE {
                    Some((DELETE, 0))
                } else if key == VK_RETURN && ui.visible(SAVE) {
                    Some((SAVE, 0))
                } else if key == VK_RETURN && ui.visible(LIST) {
                    Some((COPY, 0))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((id, code)) = action {
                if ui.visible(id) {
                    match ui.command(id, code) {
                        Ok(true) => break,
                        Ok(false) => (),
                        Err(reason) => ui.status(reason),
                    }
                }
                continue;
            }
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    }
}
impl Ui {
    fn child(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(self.hwnd, id) }
    }
    fn visible(&self, id: i32) -> bool {
        unsafe { IsWindowVisible(self.child(id)) != 0 }
    }
    fn set(&self, id: i32, text: &str) {
        unsafe {
            SetWindowTextW(self.child(id), wide(text).as_ptr());
        }
    }
    fn status(&self, text: &str) {
        self.set(STATUS, text)
    }
    fn get(&self, id: i32) -> Zeroizing<String> {
        unsafe {
            let hwnd = self.child(id);
            let len = GetWindowTextLengthW(hwnd) + 1;
            let mut chars = Zeroizing::new(vec![0u16; len as usize]);
            let n = GetWindowTextW(hwnd, chars.as_mut_ptr(), len);
            Zeroizing::new(String::from_utf16(&chars[..n as usize]).unwrap_or_default())
        }
    }
    fn send(&self, id: i32, msg: u32, wp: usize, lp: isize) -> isize {
        unsafe { SendMessageW(self.child(id), msg, wp, lp) }
    }
    fn wipe(&self) {
        for id in [PASS, MASTER, CONFIRM] {
            self.set(id, "");
            self.send(id, EM_EMPTYUNDOBUFFER, 0, 0);
        }
    }
    fn confirm(&self, s: &str) -> bool {
        unsafe {
            MessageBoxW(
                self.hwnd,
                wide(s).as_ptr(),
                w!("Tools3000 · 密码库"),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            ) == IDYES
        }
    }
    fn control(&self, id: i32, class: &str, text: &str, style: u32, rect: [i32; 4]) -> Result<()> {
        let [x, y, width, height] = rect.map(|n| n * self.dpi / 96);
        unsafe {
            let window = CreateWindowExW(
                if class == "EDIT" || class == "LISTBOX" {
                    WS_EX_CLIENTEDGE
                } else {
                    0
                },
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | style | if class == "STATIC" { 0 } else { WS_TABSTOP },
                x,
                y,
                width,
                height,
                self.hwnd,
                id as HMENU,
                GetModuleHandleW(null()),
                null(),
            );
            if window.is_null() {
                return Err(WINDOW_ERROR);
            }
            SendMessageW(window, WM_SETFONT, self.font as usize, 0);
            if class == "EDIT" {
                SendMessageW(
                    window,
                    EM_SETLIMITTEXT,
                    if id == PASS { 512 * 1024 } else { 32767 },
                    0,
                );
            }
        }
        Ok(())
    }
    fn create(&self) -> Result<()> {
        self.control(TITLE, "STATIC", "", 0, [22, 18, 704, 32])?;
        self.control(STATUS, "STATIC", "", 0, [22, 480, 704, 47])?;
        self.control(SEARCH, "EDIT", "", ES_AUTOHSCROLL as u32, [22, 62, 458, 30])?;
        self.control(
            FILTER,
            "COMBOBOX",
            "",
            CBS_DROPDOWNLIST as u32 | WS_VSCROLL,
            [492, 62, 235, 320],
        )?;
        self.control(
            LIST,
            "LISTBOX",
            "",
            (LBS_NOTIFY | LBS_EXTENDEDSEL | LBS_NOINTEGRALHEIGHT) as u32 | WS_VSCROLL,
            [22, 104, 705, 260],
        )?;
        for (id, label, x, y, width) in [
            (ADD, "新建", 22, 378, 94),
            (EDIT, "编辑条目", 124, 378, 105),
            (PIN, "置顶", 237, 378, 92),
            (HIDE, "隐藏", 337, 378, 92),
            (DELETE, "删除", 437, 378, 105),
            (COPY, "复制密码", 550, 378, 177),
            (IMPORT, "导入文件", 22, 425, 115),
            (ARCHIVE, "备份与恢复", 145, 425, 150),
            (LOCK, "立即锁定", 303, 425, 125),
            (SAVE, "保存", 470, 407, 120),
            (CANCEL, "取消", 607, 407, 120),
            (CONFIGURE, "保存设置并备份", 22, 344, 169),
            (BACKUP, "立即备份", 200, 344, 117),
            (RESTORE, "从文件恢复", 326, 344, 139),
            (DISABLE, "停用备份", 474, 344, 120),
            (END, "返回", 603, 344, 124),
            (PICK_DIR, "选择目录", 607, 98, 120),
        ] {
            self.control(id, "BUTTON", label, 0, [x, y, width, 35])?;
        }
        for (label, id, title, y) in [
            (LABEL_NAME, NAME, "描述（始终可见）", 68),
            (LABEL_CAT, CAT, "分类（可选）", 155),
            (LABEL_PASS, PASS, "密码（仅输入）", 242),
            (LABEL_DIR, DIR, "备份目录（输入已有目录的完整路径）", 68),
            (
                LABEL_MASTER,
                MASTER,
                "主密码（至少 12 个字符，恢复时填写原主密码）",
                155,
            ),
            (LABEL_CONFIRM, CONFIRM, "确认新主密码", 242),
        ] {
            self.control(label, "STATIC", title, 0, [22, y, 705, 26])?;
            if id == CAT {
                self.control(
                    id,
                    "COMBOBOX",
                    "",
                    CBS_DROPDOWN as u32 | WS_VSCROLL,
                    [22, y + 30, 705, 215],
                )?;
            } else {
                self.control(
                    id,
                    "EDIT",
                    "",
                    ES_AUTOHSCROLL as u32
                        | if matches!(id, PASS | MASTER | CONFIRM) {
                            ES_PASSWORD as u32
                        } else {
                            0
                        },
                    [22, y + 30, if id == DIR { 573 } else { 705 }, 35],
                )?;
            }
        }
        self.control(HELP, "STATIC", "", 0, [22, 393, 705, 74])?;
        Ok(())
    }
    fn page(&self, ids: &[i32], title: &str) {
        self.wipe();
        self.set(TITLE, title);
        self.status("");
        for id in SEARCH..=HELP {
            let hwnd = self.child(id);
            if !hwnd.is_null() {
                unsafe {
                    ShowWindow(
                        hwnd,
                        if ids.contains(&id) || id == TITLE || id == STATUS {
                            SW_SHOW
                        } else {
                            SW_HIDE
                        },
                    );
                }
            }
        }
    }
    fn browse(&mut self, first: bool) -> Result<()> {
        self.editing = None;
        self.page(
            &[
                SEARCH, FILTER, LIST, ADD, EDIT, PIN, HIDE, DELETE, COPY, IMPORT, ARCHIVE, LOCK,
            ],
            "搜索描述或分类    ·    Ctrl 单击多选，Shift 连选，Ctrl+A 全选当前列表",
        );
        self.set(DIR, "");
        self.set(NAME, "");
        self.status("验证有效期 1 小时。复制后请在 30 秒内粘贴，期间其他应用可能读取剪贴板。");
        self.refresh(first)?;
        unsafe {
            SetFocus(self.child(SEARCH));
        }
        Ok(())
    }
    fn edit(&mut self, index: Option<usize>) -> Result<()> {
        self.editing = index;
        let transfer = self.transfer.is_some();
        let mut ids = vec![NAME, CAT, LABEL_NAME, LABEL_CAT, SAVE, CANCEL];
        if index.is_none() && !transfer {
            ids.extend([PASS, LABEL_PASS]);
        }
        self.page(
            &ids,
            if transfer {
                "转为密码 · 仅保存纯文本，保存成功后移除原普通记录"
            } else if index.is_some() {
                "编辑条目 · 不更改密码"
            } else {
                "新建密码"
            },
        );
        self.send(CAT, CB_RESETCONTENT, 0, 0);
        for category in &self.filters {
            self.send(CAT, CB_ADDSTRING, 0, wide(category).as_ptr() as isize);
        }
        if let Some(i) = index {
            read(|v| {
                let row = v.index.entries.get(i).ok_or(SELECTION)?;
                self.set(NAME, &row.description);
                self.set(CAT, &row.category);
                Ok(())
            })?;
        } else {
            self.set(NAME, "");
            self.set(CAT, "");
        }
        self.status(if transfer {
            "系统历史、同步和备份里可能仍有副本。描述与分类中请勿填写密码。"
        } else {
            "描述与分类中请勿填写密码。"
        });
        unsafe {
            SetFocus(self.child(NAME));
        }
        Ok(())
    }
    fn refresh(&mut self, first: bool) -> Result<()> {
        let query = self.get(SEARCH).to_lowercase();
        self.last_query = query.clone();
        let mut filter = self.send(FILTER, CB_GETCURSEL, 0, 0).max(0) as usize;
        let category = filter
            .checked_sub(4)
            .and_then(|i| self.filters.get(i))
            .cloned();
        self.send(LIST, LB_RESETCONTENT, 0, 0);
        self.send(FILTER, CB_RESETCONTENT, 0, 0);
        read(|v| {
            self.filters = v
                .index
                .entries
                .iter()
                .filter(|r| !r.hidden && !r.category.is_empty())
                .map(|r| r.category.clone())
                .collect();
            self.filters.sort();
            self.filters.dedup();
            for label in ["全部分类", "已置顶", "已隐藏", "未分类"]
                .into_iter()
                .chain(self.filters.iter().map(String::as_str))
            {
                self.send(FILTER, CB_ADDSTRING, 0, wide(label).as_ptr() as isize);
            }
            if filter >= 4 {
                filter = self
                    .filters
                    .iter()
                    .position(|c| Some(c) == category.as_ref())
                    .map_or(0, |i| i + 4);
            }
            self.send(FILTER, CB_SETCURSEL, filter, 0);
            for pinned in [true, false] {
                for (i, r) in v.index.entries.iter().enumerate() {
                    if r.pinned != pinned
                        || r.hidden != (filter == 2)
                        || filter == 1 && !pinned
                        || filter == 3 && !r.category.is_empty()
                        || filter >= 4 && Some(&r.category) != category.as_ref()
                    {
                        continue;
                    }
                    if !r.description.to_lowercase().contains(&query)
                        && !r.category.to_lowercase().contains(&query)
                    {
                        continue;
                    }
                    let label = format!(
                        "{}{}{}",
                        if pinned { "★  " } else { "    " },
                        if r.category.is_empty() {
                            String::new()
                        } else {
                            format!("[{}]   ", r.category)
                        },
                        r.description
                    );
                    let pos = self.send(LIST, LB_ADDSTRING, 0, wide(&label).as_ptr() as isize);
                    if pos < 0 || self.send(LIST, LB_SETITEMDATA, pos as usize, i as isize) < 0 {
                        self.send(LIST, LB_RESETCONTENT, 0, 0);
                        return Err(WINDOW_ERROR);
                    }
                }
            }
            Ok(())
        })?;
        if first && self.send(LIST, LB_GETCOUNT, 0, 0) > 0 {
            self.send(LIST, LB_SETSEL, 1, 0);
        }
        self.buttons();
        Ok(())
    }
    fn select_row(&self, index: usize) -> bool {
        for pos in 0..self.send(LIST, LB_GETCOUNT, 0, 0) {
            if self.send(LIST, LB_GETITEMDATA, pos as usize, 0) as usize == index {
                self.send(LIST, LB_SETSEL, 0, -1);
                self.send(LIST, LB_SETSEL, 1, pos);
                self.send(LIST, LB_SETCARETINDEX, pos as usize, 0);
                self.send(LIST, LB_SETANCHORINDEX, pos as usize, 0);
                self.buttons();
                return true;
            }
        }
        false
    }
    fn selected(&self) -> Vec<usize> {
        let count = self.send(LIST, LB_GETSELCOUNT, 0, 0);
        if count <= 0 {
            return vec![];
        }
        let mut positions = vec![0i32; count as usize];
        if self.send(
            LIST,
            LB_GETSELITEMS,
            positions.len(),
            positions.as_mut_ptr() as isize,
        ) != count
        {
            return vec![];
        }
        positions
            .into_iter()
            .map(|pos| self.send(LIST, LB_GETITEMDATA, pos as usize, 0) as usize)
            .collect()
    }
    fn buttons(&self) {
        let rows = self.selected();
        for id in [COPY, EDIT, PIN, HIDE, DELETE] {
            unsafe {
                EnableWindow(
                    self.child(id),
                    i32::from(if id == DELETE {
                        !rows.is_empty()
                    } else {
                        rows.len() == 1
                    }),
                );
            }
        }
        self.set(
            DELETE,
            &if rows.len() > 1 {
                format!("删除 ({})", rows.len())
            } else {
                "删除".into()
            },
        );
        let _ = read(|v| {
            let row = rows.first().and_then(|i| v.index.entries.get(*i));
            self.set(
                PIN,
                if row.is_some_and(|r| r.pinned) {
                    "取消置顶"
                } else {
                    "置顶"
                },
            );
            self.set(
                HIDE,
                if row.is_some_and(|r| r.hidden) {
                    "取消隐藏"
                } else {
                    "隐藏"
                },
            );
            Ok(())
        });
    }
    fn choose(&self, mode: i32) -> Result<Option<PathBuf>> {
        let coordinator = crate::personal::HOST
            .get()
            .and_then(std::sync::Weak::upgrade)
            .ok_or(WINDOW_ERROR)?;
        let (title, filter) = match mode {
            PICK_DIR => ("选择加密备份目录", None),
            RESTORE => ("恢复加密备份", Some(("Tools3000", "*.t3kvault"))),
            _ => ("导入密码文件", Some(("CSV / JSON", "*.csv;*.json;*.txt"))),
        };
        let filters = filter
            .into_iter()
            .map(|(label, pattern)| serde_json::json!({"label":label,"pattern":pattern}))
            .collect::<Vec<_>>();
        let job = serde_json::json!({
            "mode": if mode==PICK_DIR{"pick_folder"}else{"open_file"},
            "ownerHwnd":self.hwnd as usize,"title":title,"filters":filters,
            "dontAddToRecent":true,"dereferenceLinks":false,
        });
        self.modal(move || {
            let result = crate::rpc_domains::dispatch_p4_worker_job(
                coordinator.registry(),
                coordinator.data_dir(),
                crate::managed_registry::WorkerMode::ShellDialog,
                job,
            );
            if result["cancelled"].as_bool() == Some(true) {
                return Ok(None);
            }
            let path = crate::clipboard_ui_bridge::parse_shell_dialog_selected_path(&result)
                .ok_or("未能打开文件选择器，请检查 Tools3000_Worker.exe。")?;
            Ok(Some(PathBuf::from(path)))
        })
    }
    fn authorize(&self, fresh: bool) -> Result<()> {
        if !fresh && auth::require().is_ok() {
            return Ok(());
        }
        self.status("请在 Windows 系统窗口完成验证。");
        let owner = self.hwnd as usize;
        self.modal(move || auth::authorize(owner as HWND, fresh))?;
        self.status("已通过验证。");
        Ok(())
    }
    // Pump the owner window while the isolated chooser or Windows broker is active.
    fn modal<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let worker = std::thread::Builder::new()
            .name("vault-modal".into())
            .spawn(job)
            .map_err(|_| WINDOW_ERROR)?;
        let mut closing = false;
        while !worker.is_finished() {
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == CLOSE || msg.message == WM_QUIT {
                        closing = true;
                        auth::lock();
                        continue;
                    }
                    if msg.message == ACTION || msg.message == WM_TIMER {
                        continue;
                    }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        let result = worker.join().map_err(|_| LOCKED)?;
        if closing {
            auth::lock();
            unsafe {
                PostMessageW(self.hwnd, CLOSE, 0, 0);
            }
            return Err(LOCKED);
        }
        result
    }
    fn command(&mut self, mut id: i32, code: u32) -> Result<bool> {
        match id {
            SEARCH if code == EN_CHANGE && self.last_query != self.get(SEARCH).to_lowercase() => {
                self.refresh(true)?
            }
            FILTER if code == CBN_SELCHANGE => self.refresh(true)?,
            LIST if code == LBN_SELCHANGE => self.buttons(),
            LOCK => {
                auth::lock();
                self.status("密码库已锁定。");
            }
            ADD => self.edit(None)?,
            CANCEL | END => {
                if self.transfer.is_some() {
                    return Ok(true);
                }
                self.browse(false)?;
            }
            SAVE => {
                self.authorize(false)?;
                let pw = self.get(PASS);
                let value = self.transfer.as_ref().map_or(&**pw, |t| &**t.value);
                if self.transfer.as_ref().is_some_and(|t| !(t.can_save)(value)) {
                    return Err("原条目已变化或正在粘贴中，请关闭本窗口后重试。");
                }
                let follow_category = self.send(FILTER, CB_GETCURSEL, 0, 0) >= 3;
                let editing = self.editing;
                let msg = save(editing, &self.get(NAME), &self.get(CAT), value)?;
                self.wipe();
                if let Some(t) = self.transfer.take() {
                    let cleared = clipboard::clear_original(self.hwnd, &t.value);
                    (t.on_saved)();
                    if !cleared {
                        unsafe {
                            MessageBoxW(
                                self.hwnd,
                                w!("已存入密码库，但无法检查系统剪贴板。请手动清空当前剪贴板。"),
                                w!("Tools3000"),
                                MB_ICONWARNING,
                            );
                        }
                    }
                    if msg.contains("失败") {
                        unsafe {
                            MessageBoxW(
                                self.hwnd,
                                wide(&msg).as_ptr(),
                                w!("Tools3000"),
                                MB_ICONWARNING,
                            );
                        }
                    }
                    return Ok(true);
                }
                self.browse(false)?;
                if let Some(index) = editing {
                    if follow_category {
                        let cat = read(|v| {
                            v.index
                                .entries
                                .get(index)
                                .map(|e| e.category.clone())
                                .ok_or(SELECTION)
                        })?;
                        let filter = self
                            .filters
                            .iter()
                            .position(|c| *c == cat)
                            .map_or(3, |n| n + 4);
                        self.send(FILTER, CB_SETCURSEL, filter, 0);
                        self.refresh(false)?;
                    }
                    if !self.select_row(index) && !self.get(SEARCH).is_empty() {
                        self.set(SEARCH, "");
                        self.refresh(false)?;
                        self.select_row(index);
                    }
                    unsafe {
                        SetFocus(self.child(LIST));
                    }
                }
                self.status(&msg);
            }
            ARCHIVE => {
                self.authorize(true)?;
                self.page(
                    &[
                        LABEL_DIR,
                        DIR,
                        PICK_DIR,
                        LABEL_MASTER,
                        MASTER,
                        LABEL_CONFIRM,
                        CONFIRM,
                        CONFIGURE,
                        BACKUP,
                        RESTORE,
                        DISABLE,
                        END,
                        HELP,
                    ],
                    "加密备份与恢复",
                );
                self.set(DIR, &read(|v| Ok(archive::folder(v)))?);
                self.set(HELP,"每次修改后自动备份，每台设备保留 30 份。恢复时合并去重，不覆盖现有条目。旧备份仍需原主密码，遗忘后无法找回。");
                self.status(if read(|v| Ok(v.dir.join(archive::CONFIG).is_file()))? {
                    "已开启自动备份。"
                } else {
                    "尚未开启自动备份。"
                });
            }
            PICK_DIR => {
                auth::require()?;
                if let Some(path) = self.choose(PICK_DIR)? {
                    self.set(DIR, &path.to_string_lossy());
                }
            }
            CONFIGURE | BACKUP | DISABLE => {
                auth::require()?;
                let password = self.get(MASTER);
                if id == CONFIGURE && password != self.get(CONFIRM) {
                    return Err("两次主密码不一致。");
                }
                self.wipe();
                if id == DISABLE && !self.confirm("确认关闭自动备份？已保存的备份文件会保留。")
                {
                    return Ok(false);
                }
                if id == CONFIGURE && !self.confirm("确认更新备份目录和主密码并立即备份？")
                {
                    return Ok(false);
                }
                let path = PathBuf::from(self.get(DIR).trim());
                let _guard = WRITER.lock().map_err(|_| INVALID)?;
                read(|v| match id {
                    DISABLE => archive::disable(v),
                    CONFIGURE => archive::snapshot(v, Some((&path, &password))),
                    _ => archive::snapshot(v, None),
                })?;
                self.status(if id == DISABLE {
                    "自动备份已停用。"
                } else {
                    "加密备份已保存。"
                });
            }
            RESTORE => {
                auth::require()?;
                let pw = self.get(MASTER);
                self.wipe();
                if pw.is_empty() {
                    return Err("请先填写备份主密码。");
                }
                if let Some(path) = self.choose(RESTORE)? {
                    if self.confirm("确认从所选备份合并条目？不会覆盖现有记录。")
                    {
                        let msg = archive::restore(&path, &pw)?;
                        self.browse(false)?;
                        self.status(&msg);
                    }
                }
            }
            IMPORT => {
                self.authorize(false)?;
                if let Some(path) = self.choose(IMPORT)? {
                    let rows = import::load(&path)?;
                    let fallback = self
                        .send(FILTER, CB_GETCURSEL, 0, 0)
                        .checked_sub(4)
                        .and_then(|i| self.filters.get(i as usize))
                        .map_or("", String::as_str);
                    if self.confirm(&import::preview(&rows, fallback)?) {
                        let msg = import::merge(rows, fallback, false)?;
                        self.browse(false)?;
                        self.status(&msg);
                    }
                }
            }
            LIST | COPY | EDIT | HIDE | PIN | DELETE => {
                if id == LIST {
                    if code != LBN_DBLCLK {
                        return Ok(false);
                    }
                    id = COPY;
                }
                let rows = self.selected();
                if rows.is_empty() || id != DELETE && rows.len() != 1 {
                    return Err(SELECTION);
                }
                self.authorize(false)?;
                if self.selected() != rows {
                    return Err("选择已变化，请重新操作。");
                }
                let i = rows[0];
                match id {
                    EDIT => self.edit(Some(i))?,
                    COPY => {
                        let host = crate::personal::HOST
                            .get()
                            .and_then(std::sync::Weak::upgrade)
                            .ok_or(WINDOW_ERROR)?;
                        let owner = host.bound_hwnd_raw() as HWND;
                        if owner.is_null() {
                            return Err(WINDOW_ERROR);
                        }
                        read(|v| {
                            v.current()?;
                            let row = v.index.entries.get(i).ok_or(SELECTION)?;
                            let text = secret(row)?;
                            if tag(&v.index.match_key, &text) != row.match_tag {
                                return Err(INVALID);
                            }
                            clipboard::copy(owner, &text)
                        })?;
                        host.show_toast_best_effort("密码已复制。请在 30 秒内粘贴。");
                        return Ok(true);
                    }
                    _ => {
                        if id == DELETE
                            && (!self.confirm(&format!(
                                "确认删除选中的 {} 条密码？此操作无法撤销。",
                                rows.len()
                            )) || rows != self.selected())
                        {
                            return Ok(false);
                        }
                        let msg = change(|entries, _| {
                            match id {
                                DELETE => remove(entries, &rows)?,
                                PIN => {
                                    let e = entries.get_mut(i).ok_or(SELECTION)?;
                                    e.hidden = false;
                                    e.pinned = !e.pinned;
                                }
                                HIDE => {
                                    let e = entries.get_mut(i).ok_or(SELECTION)?;
                                    e.pinned = false;
                                    e.hidden = !e.hidden;
                                }
                                _ => return Err(SELECTION),
                            }
                            Ok("已保存。".into())
                        })?;
                        self.refresh(false)?;
                        if id != DELETE {
                            self.select_row(i);
                        }
                        self.status(&msg);
                    }
                }
            }
            _ => (),
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_list_maps_visible_positions_to_original_indices() {
        // The owner never becomes visible and no live vault is opened.
        unsafe {
            let class = w!("Tools3000.Native.PasswordVault.Test");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let owner = CreateWindowExW(
                0,
                class,
                w!("test"),
                WS_POPUP,
                0,
                0,
                770,
                574,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!owner.is_null());
            let mut ui = Ui {
                hwnd: owner,
                font: null_mut(),
                dpi: 96,
                transfer: None,
                editing: None,
                filters: Vec::new(),
                last_query: String::new(),
            };
            ui.create().unwrap();
            ui.edit(None).unwrap();
            assert_ne!(GetWindowLongW(ui.child(PASS), GWL_STYLE) & ES_PASSWORD, 0);
            assert_ne!(
                GetWindowLongW(ui.child(SAVE), GWL_STYLE) as u32 & WS_VISIBLE,
                0
            );
            assert_eq!(
                GetWindowLongW(ui.child(LIST), GWL_STYLE) as u32 & WS_VISIBLE,
                0
            );
            ui.set(PASS, "synthetic-only");
            ui.send(SAVE, BM_CLICK, 0, 0);
            let mut event = MSG::default();
            let mut posted = false;
            while PeekMessageW(&mut event, owner, ACTION, ACTION, PM_REMOVE) != 0 {
                if event.wParam & 0xffff == SAVE as usize {
                    posted = true;
                }
            }
            assert!(posted, "Save button did not dispatch the deferred command");
            ui.page(&[LIST, DELETE, COPY, EDIT], "test");
            assert!(ui.get(PASS).is_empty());
            for (position, index) in [4, 1, 3].into_iter().enumerate() {
                let n = ui.send(LIST, LB_ADDSTRING, 0, w!("fixture") as isize);
                assert_eq!(n, position as isize);
                assert_ne!(ui.send(LIST, LB_SETITEMDATA, position, index), -1);
            }
            ui.send(LIST, LB_SETSEL, 1, -1);
            assert_eq!(ui.selected(), vec![4, 1, 3]);
            ui.send(LIST, LB_SETSEL, 0, 1);
            assert_eq!(ui.selected(), vec![4, 3]);
            ui.buttons();
            assert_eq!(ui.get(DELETE).as_str(), "删除 (2)");
            assert_eq!(
                windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(ui.child(COPY)),
                0
            );
            assert_ne!(
                windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(ui.child(DELETE)),
                0
            );
            assert!(ui.select_row(3));
            assert_eq!(ui.selected(), vec![3]);
            assert_ne!(
                windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(ui.child(COPY)),
                0
            );
            ui.send(LIST, LB_RESETCONTENT, 0, 0);
            assert!(ui.selected().is_empty());
        }
    }
}
