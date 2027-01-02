//! Safe Auto-Type for the password vault.
//! Captures the foreground window before opening the vault, verifies focus returns
//! to that exact window, waits for physical modifiers to clear, and injects Unicode
//! keystrokes tagged as internal synthetic events so nothing touches the clipboard.
use super::Result;
use std::{
    mem::size_of,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            KEYEVENTF_UNICODE, SendInput, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_TAB,
        },
        WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow, SW_HIDE, SW_RESTORE,
            SetForegroundWindow, ShowWindowAsync,
        },
    },
};

const NO_TARGET: &str = "未找到可键入的原目标窗口，请先点击目标输入框再打开密码库。";
const FOCUS_LOST: &str = "未能切回原目标窗口，已取消自动键入以防误输入。";
const SEND_FAILED: &str = "自动键入未完整送达，请改用安全复制。";

static TARGET_HWND: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Segment<'a> {
    Text(&'a str),
    Tab,
}

pub(super) fn capture_target() {
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() {
        TARGET_HWND.store(0, Ordering::Release);
        return;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(fg, &mut pid) };
    if pid == 0 || pid == std::process::id() {
        TARGET_HWND.store(0, Ordering::Release);
        return;
    }
    TARGET_HWND.store(fg as usize, Ordering::Release);
}

pub(super) fn clear_target() {
    TARGET_HWND.store(0, Ordering::Release);
}

fn validate_target(raw: usize, vault_hwnd: HWND, vault_pid: u32) -> Result<HWND> {
    if raw == 0 {
        return Err(NO_TARGET);
    }
    let hwnd = raw as HWND;
    if hwnd == vault_hwnd || unsafe { IsWindow(hwnd) } == 0 {
        return Err(NO_TARGET);
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 || pid == std::process::id() || (vault_pid != 0 && pid == vault_pid) {
        return Err(NO_TARGET);
    }
    Ok(hwnd)
}

fn extra_info() -> usize {
    t3k_hooks::constants::TAG_INTERNAL_KB
}

pub(super) fn build_inputs(segments: &[Segment<'_>]) -> Vec<INPUT> {
    let mut out = Vec::new();
    let tag = extra_info();
    for seg in segments {
        match *seg {
            Segment::Tab => {
                out.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_TAB,
                            wScan: 0,
                            dwFlags: 0,
                            time: 0,
                            dwExtraInfo: tag,
                        },
                    },
                });
                out.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_TAB,
                            wScan: 0,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: tag,
                        },
                    },
                });
            }
            Segment::Text(text) => {
                for unit in text.encode_utf16() {
                    if matches!(unit, 0 | 0x000A | 0x000D) {
                        continue;
                    }
                    out.push(INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: 0,
                                wScan: unit,
                                dwFlags: KEYEVENTF_UNICODE,
                                time: 0,
                                dwExtraInfo: tag,
                            },
                        },
                    });
                    out.push(INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: 0,
                                wScan: unit,
                                dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                                time: 0,
                                dwExtraInfo: tag,
                            },
                        },
                    });
                }
            }
        }
    }
    out
}

fn zeroize_inputs(inputs: &mut [INPUT]) {
    let byte_len = std::mem::size_of_val(inputs);
    let ptr = inputs.as_mut_ptr().cast::<u8>();
    for i in 0..byte_len {
        unsafe { std::ptr::write_volatile(ptr.add(i), 0u8) };
    }
    std::sync::atomic::compiler_fence(Ordering::SeqCst);
}

fn modifiers_down() -> bool {
    const MODS: [u16; 5] = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN];
    MODS.iter()
        .any(|&vk| unsafe { (GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000) != 0 })
}

pub(super) fn send_to_captured(
    vault_hwnd: HWND,
    vault_pid: u32,
    segments: &[Segment<'_>],
) -> Result<()> {
    let target = validate_target(TARGET_HWND.load(Ordering::Acquire), vault_hwnd, vault_pid)?;
    let mut inputs = build_inputs(segments);
    if inputs.is_empty() {
        return Err(SEND_FAILED);
    }

    unsafe {
        if !vault_hwnd.is_null() {
            ShowWindowAsync(vault_hwnd, SW_HIDE);
        }
        if IsIconic(target) != 0 {
            ShowWindowAsync(target, SW_RESTORE);
        }
        SetForegroundWindow(target);
    }

    let mut focused = false;
    for _ in 0..22 {
        if unsafe { GetForegroundWindow() } == target {
            focused = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    if !focused {
        zeroize_inputs(&mut inputs);
        return Err(FOCUS_LOST);
    }

    for _ in 0..30 {
        if !modifiers_down() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(Duration::from_millis(30));

    let mut sent_ok = true;
    for chunk in inputs.chunks(16) {
        if unsafe { GetForegroundWindow() } != target {
            sent_ok = false;
            break;
        }
        let n = unsafe { SendInput(chunk.len() as u32, chunk.as_ptr(), size_of::<INPUT>() as i32) };
        if n as usize != chunk.len() {
            sent_ok = false;
            break;
        }
        thread::sleep(Duration::from_millis(4));
    }
    zeroize_inputs(&mut inputs);
    if !sent_ok {
        return Err(SEND_FAILED);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_inputs_encodes_unicode_tab_and_strips_newlines() {
        let mut events = build_inputs(&[
            Segment::Text("ab\r\n中"),
            Segment::Tab,
            Segment::Text("12"),
        ]);
        // 'a', 'b', '中', Tab, '1', '2' => 6 keystrokes => 12 INPUT events
        assert_eq!(events.len(), 12);
        unsafe {
            assert_eq!(events[0].Anonymous.ki.wScan, 'a' as u16);
            assert_eq!(events[0].Anonymous.ki.dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(events[0].Anonymous.ki.dwExtraInfo, extra_info());
            assert_eq!(events[6].Anonymous.ki.wVk, VK_TAB);
            assert_eq!(events[7].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
        }
        zeroize_inputs(&mut events);
        unsafe {
            assert_eq!(events[0].Anonymous.ki.wScan, 0);
        }
    }

    #[test]
    fn rejects_empty_target_window() {
        assert!(validate_target(0, std::ptr::null_mut(), 0).is_err());
    }
}
