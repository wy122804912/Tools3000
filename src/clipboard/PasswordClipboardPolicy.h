#pragma once

#include <windows.h>
#include <string>

namespace tools3000::clipboard {

struct PasswordClipboardPolicy {
    static constexpr UINT lifetimeMs = 30000;
    static constexpr UINT retryMs = 250;

    static bool mayClear(DWORD copied, DWORD current, bool sameOwner, bool marked) {
        return copied != 0 && copied == current && sameOwner && marked;
    }

    static UINT remaining(uint64_t deadline, uint64_t now) {
        return now < deadline ? static_cast<UINT>(deadline - now) : 0;
    }

    // The private marker and all Windows opt-outs must succeed before any text is published.
    template<class Write>
    static bool publish(Write write, UINT marker, UINT exclude, UINT ignore, UINT history, UINT cloud,
                        const std::wstring& text) {
        const DWORD on = 1, off = 0;
        return marker && exclude && ignore && history && cloud &&
               write(marker, &on, sizeof(on)) &&
               write(exclude, &on, sizeof(on)) &&
               write(ignore, &on, sizeof(on)) &&
               write(history, &off, sizeof(off)) &&
               write(cloud, &off, sizeof(off)) &&
               write(CF_UNICODETEXT, text.c_str(), (text.size() + 1) * sizeof(wchar_t));
    }
};
}  // namespace tools3000::clipboard
