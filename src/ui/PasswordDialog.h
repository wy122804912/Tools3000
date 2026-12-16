#pragma once

#include <cstdint>
#include <nlohmann/json_fwd.hpp>

namespace tools3000::ui {
void showPasswordDialog(const nlohmann::json& labels, uint64_t sourceId, uint64_t updatedAt);
bool activatePasswordDialog();
}
