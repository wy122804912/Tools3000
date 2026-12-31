use super::{Result, auth};
use std::{
    mem::size_of_val,
    ptr::null_mut,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HWND},
    System::{DataExchange::*, Memory::*},
};
use zeroize::{Zeroize, Zeroizing};
static SEQUENCE: AtomicU32 = AtomicU32::new(0);
const ERROR: &str = "无法安全写入剪贴板，请稍后重试。";
const MARKER: &str = "Tools3000_ClipboardPassword";
fn format(name: &str) -> u32 {
    let wide = name.encode_utf16().chain([0]).collect::<Vec<_>>();
    unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
}
fn put<T>(fmt: u32, data: &[T]) -> Result<()> {
    if fmt == 0 {
        return Err(ERROR);
    }
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size_of_val(data));
        if mem.is_null() {
            return Err(ERROR);
        }
        let p = GlobalLock(mem);
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(data.as_ptr().cast::<u8>(), p.cast(), size_of_val(data));
            GlobalUnlock(mem);
            if !SetClipboardData(fmt, mem).is_null() {
                return Ok(());
            }
            let p = GlobalLock(mem);
            if !p.is_null() {
                std::slice::from_raw_parts_mut(p.cast::<u8>(), size_of_val(data)).zeroize();
                GlobalUnlock(mem);
            }
        }
        GlobalFree(mem);
    }
    Err(ERROR)
}
fn clear(seq: u32) -> bool {
    if seq == 0 || SEQUENCE.load(Ordering::Acquire) != seq {
        return true;
    }
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return false;
        }
        let done = SEQUENCE.load(Ordering::Acquire) != seq
            || GetClipboardSequenceNumber() != seq
            || IsClipboardFormatAvailable(format(MARKER)) == 0
            || EmptyClipboard() != 0;
        CloseClipboard();
        if done {
            let _ = SEQUENCE.compare_exchange(seq, 0, Ordering::AcqRel, Ordering::Acquire);
        }
        done
    }
}
pub(super) fn expire() {
    clear(SEQUENCE.load(Ordering::Acquire));
}
/// A history entry may still be the current ordinary, unmarked clipboard item.
/// Do not modify the clipboard unless its complete UTF-16 payload matches.
pub(super) fn clear_original(owner: HWND, value: &str) -> bool {
    const UNICODE_TEXT: u32 = 13;
    let expected = Zeroizing::new(value.encode_utf16().chain([0]).collect::<Vec<_>>());
    unsafe {
        if OpenClipboard(owner) == 0 {
            return false;
        }
        let result = if IsClipboardFormatAvailable(UNICODE_TEXT) == 0 {
            true
        } else {
            let handle = GetClipboardData(UNICODE_TEXT);
            let ptr = if handle.is_null() {
                null_mut()
            } else {
                GlobalLock(handle)
            };
            if ptr.is_null() {
                false
            } else {
                let same = GlobalSize(handle) >= size_of_val(&expected[..])
                    && std::slice::from_raw_parts(ptr.cast::<u16>(), expected.len())
                        == &expected[..];
                GlobalUnlock(handle);
                !same || EmptyClipboard() != 0
            }
        };
        CloseClipboard();
        result
    }
}
pub(super) fn copy(owner: HWND, value: &str) -> Result<()> {
    let data = Zeroizing::new(value.encode_utf16().chain([0]).collect::<Vec<_>>());
    auth::require()?;
    let seq = unsafe {
        if OpenClipboard(owner) == 0 {
            return Err(ERROR);
        }
        let result = (|| {
            if EmptyClipboard() == 0 {
                return Err(ERROR);
            }
            for (name, n) in [
                (MARKER, 1u32),
                ("ExcludeClipboardContentFromMonitorProcessing", 1),
                ("Clipboard Viewer Ignore", 1),
                ("CanIncludeInClipboardHistory", 0),
                ("CanUploadToCloudClipboard", 0),
            ] {
                put(format(name), &[n])?;
            }
            auth::require()?;
            put(13, &data[..])?;
            let seq = GetClipboardSequenceNumber();
            if seq == 0 {
                return Err(ERROR);
            }
            SEQUENCE.store(seq, Ordering::Release);
            Ok(seq)
        })();
        if result.is_err() {
            EmptyClipboard();
        }
        CloseClipboard();
        result?
    };
    if std::thread::Builder::new()
        .name("vault-expiry".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            while !clear(seq) {
                std::thread::sleep(Duration::from_millis(250));
            }
        })
        .is_err()
    {
        clear(seq);
        return Err(ERROR);
    }
    Ok(())
}
