// ─────────────────────────────────────────────────────────────────────────────
// ClipboardDevActions.cpp — 剪贴板开发者模式（一键脱敏粘贴/复制 & 双条 Diff 唤醒）
// ─────────────────────────────────────────────────────────────────────────────

#include "clipboard/ClipboardManager.h"
#include "core/diagnostics/FeedbackDiagnosticService.h"
#include "core/logger/Logger.h"
#include "core/utils/WinUtils.h"

namespace tools3000::clipboard {

bool ClipboardManager::activateRedactedItem(
    uint64_t id,
    bool autoPaste,
    HWND targetHwnd,
    bool recoveredFromFocusLoss,
    uint32_t* outReplacements) {
    if (outReplacements) {
        *outReplacements = 0;
    }
    if (id == 0) {
        return false;
    }
    const auto item = getItem(id);
    if (!item.is_object()) {
        return false;
    }
    const std::string kind = item.value("kind", "text");
    if (kind != "text" && kind != "color") {
        return false;
    }
    const std::string text = item.value("text", "");
    if (text.empty()) {
        return false;
    }

    const auto report = tools3000::core::FeedbackDiagnosticService::redactSensitiveText(text);
    const std::wstring wtext = tools3000::core::WinUtils::utf8ToWstring(report.redactedText);
    const bool ok = writeTextToSystemClipboard(wtext, {}, {});
    if (!ok) {
        LOG_WARN("ClipboardManager: activateRedactedItem failed to write clipboard (id={})", id);
        return false;
    }
    if (outReplacements) {
        *outReplacements = report.totalReplacements;
    }
    LOG_INFO("ClipboardManager: activateRedactedItem succeeded (id={}, replacements={}, autoPaste={})",
             id, report.totalReplacements, autoPaste);
    if (autoPaste) {
        sendCtrlVPasteAsync(targetHwnd, recoveredFromFocusLoss);
    }
    return true;
}

}  // namespace tools3000::clipboard
