# 剪贴板与搜索结果右键「发送到手机」说明

## 目标

在 Tools3000 桌面端的 **剪贴板历史右键菜单** 与 **搜索结果右键菜单** 中增加「发送到手机」入口，复用现有 `LanSync` 局域网 / OpenVPN AES-256-GCM 加密同步通道，一键向在线 Android 手机推送内容。

## 入口与支持类型

1. **剪贴板右键菜单（Slint）**
   - 非回收站模式下显示「发送到手机」（使用矢量图标 `smartphone.svg`）；
   - `text` / `color`：发送 `clipboard.upsert` 加密消息；
   - `image`：通过现有 `file.offer` + HTTP 流式下载接口发送图片文件（展示名 `clipboard_<id><ext>`）；
   - `files`：逐行解析有效本地文件并发送 `file.offer`；
   - 后台线程执行并在 `ToastOverlay` 给出结果提示。

2. **搜索结果右键菜单（GPUI）**
   - 常规文件（`result_type == "file" && !is_dir`）：调用异步 IPC `clipboard.lanSendPath` 推送文件；
   - 书签 / 系统命令（`result_type == "bookmark" || "command"`）：调用异步 IPC `clipboard.lanSendText` 发送文本；
   - 结果通过 `AsyncUiUpdate::ActionNotice` 在搜索窗底部/提示栏展示。

## 安全与性能边界

- 剪贴板回收站模式不显示「发送到手机」；
- 受保护密码文本（`item.isPassword` 或 `PasswordVault::protectedText(text)`）拒绝外发并返回 `protected_password`；
- 文件哈希（SHA-256）与发送逻辑均在后台线程 / 异步 IPC 中执行，不阻塞 UI 线程；
- 文件名统一经 `sanitizeFileName` 清洗，阻断路径穿越与非法字符；
- 严格补齐 16 语种词典（`clipboard.actionSendToPhone` 与 `lanSync.{sendToPhone,textSent,sendNeedEngine}`），零 Unicode Emoji。

## 修改文件清单

- `docs/LAN_SYNC_CONTEXT_MENU.md`
- `src/clipboard/LanSync.h`
- `src/clipboard/LanSync.cpp`
- `src/clipboard_ui/ui/icons/smartphone.svg`
- `src/clipboard_ui/ui/icons.slint`
- `src/clipboard_ui/ui/tokens.slint`
- `src/clipboard_ui/src/ui_runtime/appearance.rs`
- `src/clipboard_ui/ui/clipboard.slint`
- `src/clipboard_ui/src/ui_runtime.rs`
- `src/ui/SlintClipboardWindow.cpp`
- `src/ui_gpui/gpui_host/src/views/search/actions.rs`
- `src/ui_gpui/gpui_host/src/views/search/render_overlays.rs`
- `i18n/locales/*.json`（16 语种）
- `tests/unit/test_lan_sync.cpp`

## 验证方式

1. `git diff --check`
2. `node scripts/gates/run-static-gates.mjs`
3. Windows 离线增量构建与定向单测：
   - `cargo build --release --locked --offline -p tools3000_clipboard_ui -p tools3000_gpui_host`
   - `cargo test --release --locked --offline -p tools3000_clipboard_ui`
   - `cmake --build build --config Release --parallel 4 --target Tools3000 Tools3000Tests_Core`
4. `build\bin\Release\Tools3000Tests_Core.exe --gtest_filter=LanSyncTest.*`

## PC 端离线待发队列与 Android v0.1.0-m3.1 联调发布

### PC 端离线待发队列（`src/clipboard/LanSync.cpp`）

- 内存队列 `pendingOutbound`：最多保留 64 条、24 小时 TTL；
- 仅在已配对但设备当前离线时，针对未在线的 `deviceId` 入队文本（`clipboard.upsert`）、图片或文件（`file.offer`），并返回 `queued: true`；
- `offeredFiles` 达 128 条上限时优先清理超 24 小时旧记录，避免误清等待下载的离线文件；
- 手机 WebSocket 接入 `handleWsSession` 时先清理同 `deviceId` 旧僵尸连接，再自动调用 `flushPendingOutboundForClient` 补发排队消息。

### UI 提示与词典

- 16 语种词典 `lanSync` 新增 `queuedOffline`；
- 设置页「发送文件到手机」、搜索结果「发送到手机」、剪贴板右键「发送到手机」在离线入队时均显示「手机离线，已加入待发队列（上线后自动推送）」。

### Android 端 `v0.1.0-m3.1`（`versionCode = 5`）

- 方案 B 零功耗保活：无 `WAKE_LOCK` / `WifiLock` / 息屏闹钟，息屏暂停轮询与心跳，亮屏/解锁/切回前台秒连并自动补推；
- 检查更新 403/429 自动回退 GitHub 官网 `/releases/latest` + `/releases/expanded_assets/<tag>`；
- 构建产物发布至 `wy122804912/Tools3000-Android` Release `v0.1.0-m3.1`。
