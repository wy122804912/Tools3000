#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

namespace tools3000::common {

inline UINT passwordClipboardFormat() noexcept {
    static const UINT format = RegisterClipboardFormatW(L"Tools3000_ClipboardPassword");
    return format;
}

// 读取方须在打开剪贴板之后检查，确保标记和即将读取的内容属于同一次复制。
inline bool isPasswordClipboard() noexcept {
    const UINT format = passwordClipboardFormat();
    return format != 0 && IsClipboardFormatAvailable(format) != FALSE;
}

}  // namespace tools3000::common
