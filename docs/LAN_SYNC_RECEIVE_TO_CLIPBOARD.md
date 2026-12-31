# 手机发送到电脑后自动进入剪贴板设计说明

## 背景与目标

用户在手机端（`Tools3000-Android`）通过局域网或 OpenVPN 向电脑发送内容后，希望直接进入电脑剪贴板历史并写入 Windows 系统剪贴板，实现接收即 `Ctrl+V` 粘贴。

本次改动仅涉及 PC 端（`src/clipboard/ClipboardManager.h`、`src/clipboard/ClipboardManager.cpp`、`src/clipboard/LanSync.cpp`、`tests/unit/test_lan_sync.cpp`），Android 端协议保持向后兼容，无需修改或重发 APK。

## 接收路由规则

### 1. 文本与颜色（`clipboard.upsert`）

- 沿用 `LanSync` 的防回环 `echoCache` 与密码库拦截（`PasswordVault::protectedText`）。
- 修正既有缺陷：`kind == "color"` 写入 Rust 内核时误传 `2`（`ClipKind::Files`），现修正为 `3`（`ClipKind::Color`）。
- 当剪贴板历史启用且存储就绪时，写入历史、恢复备注并通知 UI；若 `autoCopy` 开启则激活写回系统剪贴板。
- 若剪贴板历史已关闭，或因上限/异常未能入库，但 `autoCopy` 开启时，兜底调用 `ClipboardManager::copyTextToSystemClipboard` 直接写入系统剪贴板。

### 2. 文件与图片（`POST /api/v1/files`）

文件仍完整保留在 `data/lan_sync/received/` 目录下，同时按如下规则导入剪贴板：

- **静态图片**：扩展名为 `.png` / `.jpg` / `.jpeg` / `.bmp` / `.webp`（不含 `.gif` 动图），且体积不超过 `maxImageMb` 并可通过 WIC 解码时：
  - `.png` 直接复用原字节，其他静态格式通过 WIC 校正 EXIF Orientation 后转码为无损 PNG；
  - 按 `ClipKind::Image`（`1`）保存 PNG blob 与 360px 缩略图并写入历史，来源标签复用 `手机 · <设备名>` / `手机`；
  - `autoCopy` 开启时将 `PNG` + `CF_BITMAP` + `CF_DIB` 写入系统剪贴板，可直接粘贴到微信、浏览器、Office、画图等应用。
- **其他文件与回退**：普通文件、`.gif` 动图、超过 `maxImageMb` 的大图或 WIC 解码失败的图片：
  - 按 `ClipKind::Files`（`2`）写入绝对路径到剪贴板历史；
  - `autoCopy` 开启时以 `CF_HDROP` 写入系统剪贴板，可直接粘贴到资源管理器、桌面、微信或上传框。
- HTTP 200 响应额外返回 `clipboardCopied` 与 `clipboardHistoryId` 两个可选字段（旧版 Android 客户端直接忽略）。

## 安全与防回环

- 所有系统剪贴板写入均经过 `InternalBypassGuard`，不会触发 `ClipboardManager` 二次采集。
- `LanSync::pushLoop` 仅同步 `text` / `color`，不会把接收到的图片或文件回推手机。
- 密码库受保护文本仍严格拦截，绝不进入剪贴板历史或自动复制通道。
