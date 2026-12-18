#pragma once

#include <windows.h>
#include <string>

namespace tools3000::ui::dev_toolbox_host {

using ShowSettings = void (*)(const std::string& page, const std::string& subTab);

void registerHandlers();
void allowSettingsRequest(HWND hwnd);
bool handleSettingsRequest(UINT msg, WPARAM wParam, LPARAM lParam, ShowSettings showSettings);

}  // namespace tools3000::ui::dev_toolbox_host
