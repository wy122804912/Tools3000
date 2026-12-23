#pragma once
// ─────────────────────────────────────────────────────────────────────────────
// SlintClipboardDevActions.h — Slint 剪贴板开发者模式 action 委托（脱敏粘贴/复制 & 双条 Diff）
// ─────────────────────────────────────────────────────────────────────────────

#include "clipboard/ClipboardManager.h"
#include "core/logger/Logger.h"
#include "ui/DevToolboxHost.h"

#include <nlohmann/json.hpp>

#include <cstdint>
#include <string>
#include <thread>

namespace tools3000::ui::slint_clip_dev {

inline bool handlePasteRedactedItemAction(
    const nlohmann::json& msg,
    tools3000::clipboard::ClipboardManager& mgr,
    bool windowPinned,
    HWND target,
    bool recoveredFromFocusLoss) {
    const uint64_t id = msg.value("id", static_cast<uint64_t>(0));
    const auto s = mgr.getSettings();
    const bool autoPaste = msg.value("autoPaste", s.autoPaste);
    (void)windowPinned;
    std::thread([id, autoPaste, target, recoveredFromFocusLoss]() {
        uint32_t replacements = 0;
        if (!tools3000::clipboard::ClipboardManager::instance().activateRedactedItem(
                id, autoPaste, target, recoveredFromFocusLoss, &replacements)) {
            LOG_WARN("SlintClipboardWindow: activateRedactedItem failed (id={}, autoPaste={}, target=0x{:X})",
                     id, autoPaste, reinterpret_cast<uintptr_t>(target));
        }
    }).detach();
    return true;
}

inline bool handlePasteItemAction(
    const nlohmann::json& msg,
    tools3000::clipboard::ClipboardManager& mgr,
    HWND target,
    bool recoveredFromFocusLoss) {
    const uint64_t id = msg.value("id", static_cast<uint64_t>(0));
    const auto s = mgr.getSettings();
    const bool plain = msg.value("plainTextOnly", s.plainTextByDefault);
    const bool autoPaste = msg.value("autoPaste", s.autoPaste);
    std::thread([id, plain, autoPaste, target, recoveredFromFocusLoss]() {
        if (!tools3000::clipboard::ClipboardManager::instance().activateItem(
                id, plain, autoPaste, target, recoveredFromFocusLoss)) {
            LOG_WARN("SlintClipboardWindow: activateItem failed (id={}, plain={}, autoPaste={}, target=0x{:X})",
                     id, plain, autoPaste, reinterpret_cast<uintptr_t>(target));
        }
    }).detach();
    return true;
}

inline bool handleDiffItemsAction(
    const nlohmann::json& msg,
    tools3000::clipboard::ClipboardManager& mgr) {
    const uint64_t leftId = msg.value("leftId", static_cast<uint64_t>(0));
    const uint64_t rightId = msg.value("rightId", static_cast<uint64_t>(0));
    if (leftId == 0 || rightId == 0 || leftId == rightId) return true;
    const auto leftItem = mgr.getItem(leftId);
    const auto rightItem = mgr.getItem(rightId);
    if (!leftItem.is_object() || !rightItem.is_object()) return true;
    const std::string lk = leftItem.value("kind", "text");
    const std::string rk = rightItem.value("kind", "text");
    if ((lk != "text" && lk != "color") || (rk != "text" && rk != "color")) return true;
    const std::string leftText = leftItem.value("text", "");
    const std::string rightText = rightItem.value("text", "");
    if (leftText.empty() && rightText.empty()) return true;
    auto makeLabel = [](uint64_t id, const nlohmann::json& item) {
        const std::string note = item.value("note", std::string{});
        return note.empty() ? ("#" + std::to_string(id)) : ("#" + std::to_string(id) + " " + note);
    };
    const std::string leftLabel = makeLabel(leftId, leftItem);
    const std::string rightLabel = makeLabel(rightId, rightItem);
    std::thread([leftLabel, leftText, rightLabel, rightText]() {
        if (!tools3000::ui::dev_toolbox_host::openWithDiff(
                leftLabel, leftText, rightLabel, rightText)) {
            LOG_WARN("SlintClipboardWindow: openWithDiff failed");
        }
    }).detach();
    return true;
}

}  // namespace tools3000::ui::slint_clip_dev
