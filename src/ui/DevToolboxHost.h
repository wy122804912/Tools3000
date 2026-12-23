#pragma once

#include <windows.h>
#include <string>

namespace tools3000::ui::dev_toolbox_host {

using ShowSettings = void (*)(const std::string& page, const std::string& subTab);

void registerHandlers();
void allowSettingsRequest(HWND hwnd);
bool handleSettingsRequest(UINT msg, WPARAM wParam, LPARAM lParam, ShowSettings showSettings);
bool openWithDiff(const std::string& leftLabel, const std::string& leftText,
                  const std::string& rightLabel, const std::string& rightText);

}  // namespace tools3000::ui::dev_toolbox_host
