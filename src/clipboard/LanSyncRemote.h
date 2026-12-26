#pragma once
#ifndef TOOLS3000_CLIPBOARD_LANSYNCREMOTE_H
#define TOOLS3000_CLIPBOARD_LANSYNCREMOTE_H

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <string>
#include <string_view>

namespace tools3000::clipboard::lan_sync {

/// 判断是否为白名单允许的远程控制动作
bool isAllowedRemoteAction(std::string_view action);

/// 返回按键类远程控制动作对应的 Win32 VK 虚拟键码；非按键动作返回 0
uint16_t virtualKeyForRemoteAction(std::string_view action);

/// 执行按键类远程控制动作（媒体/音量/翻页/Esc）
bool executeRemoteKeyAction(std::string_view action);

/// 执行系统锁屏动作
bool executeLockScreenAction();

/// 截取主显示器画面并通过 WIC 无损编码为 PNG
bool capturePrimaryScreenToPng(const std::filesystem::path& outPngPath, std::string& outError);

/// 清理远程截图目录，仅保留最新 maxKeep 张 PNG 与显式指定的 keepPath
void pruneOldRemoteScreenshots(const std::filesystem::path& dir, size_t maxKeep = 5,
                               const std::filesystem::path& keepPath = {});

}  // namespace tools3000::clipboard::lan_sync

#endif  // TOOLS3000_CLIPBOARD_LANSYNCREMOTE_H
