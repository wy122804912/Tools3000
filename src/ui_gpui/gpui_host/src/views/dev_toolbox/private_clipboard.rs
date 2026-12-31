use windows::{
    core::{w, Owned, PCWSTR},
    Win32::{
        Foundation::{HANDLE, HGLOBAL},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT},
            Ole::CF_UNICODETEXT,
            Threading::GetCurrentProcessId,
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    },
};

type Item = (u32, Owned<HGLOBAL>);

fn block(len: usize, fill: impl FnOnce(&mut [u8])) -> Option<Owned<HGLOBAL>> {
    if len > isize::MAX as usize {
        return None;
    }
    unsafe {
        let mem = Owned::new(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len).ok()?);
        let ptr = GlobalLock(*mem).cast::<u8>();
        if ptr.is_null() {
            return None;
        }
        fill(std::slice::from_raw_parts_mut(ptr, len));
        let _ = GlobalUnlock(*mem);
        Some(mem)
    }
}

fn flag(name: PCWSTR, value: u32) -> Option<Item> {
    let format = unsafe { RegisterClipboardFormatW(name) };
    if format == 0 {
        return None;
    }
    Some((
        format,
        block(4, |buf| buf.copy_from_slice(&value.to_le_bytes()))?,
    ))
}

// 打开剪贴板前准备好全部数据。直接写入零初始化的共享缓冲区，末尾保留 UTF-16 NUL。
fn prepare(text: &str) -> Option<[Item; 5]> {
    let len = text.encode_utf16().count().checked_add(1)?.checked_mul(2)?;
    Some([
        flag(w!("ExcludeClipboardContentFromMonitorProcessing"), 1)?,
        flag(w!("CanIncludeInClipboardHistory"), 0)?,
        flag(w!("CanUploadToCloudClipboard"), 0)?,
        flag(w!("Clipboard Viewer Ignore"), 0)?,
        (
            CF_UNICODETEXT.0 as u32,
            block(len, |buf| {
                for (dst, unit) in buf.chunks_exact_mut(2).zip(text.encode_utf16()) {
                    dst.copy_from_slice(&unit.to_le_bytes());
                }
            })?,
        ),
    ])
}

pub(super) fn copy(text: &str) -> bool {
    if text.is_empty() || text.contains('\0') {
        return false;
    }
    unsafe {
        let owner = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(owner, Some(&mut pid));
        if pid != GetCurrentProcessId() {
            return false;
        }
        let Some(items) = prepare(text) else {
            return false;
        };
        if OpenClipboard(Some(owner)).is_err() {
            return false;
        }
        // 同一次打开中先写隐私标志，再写密码。任一标志失败立即停止，禁止普通复制兜底。
        let ok = EmptyClipboard().is_ok()
            && items.into_iter().all(|(format, mem)| {
                if SetClipboardData(format, Some(HANDLE((*mem).0))).is_err() {
                    return false;
                }
                std::mem::forget(mem); // 写入成功后内存归系统所有。
                true
            });
        CloseClipboard().is_ok() && ok
    }
}
