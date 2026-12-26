# 电脑轻量遥控与快捷动作板（`remote.action`）设计说明

## 背景与目标

基于现有 `LanSync` AES-256-GCM 加密 WebSocket 通道，为 `Tools3000-Android` 与桌面端 `Tools3000` 增加轻量、安全的电脑遥控与快捷动作板，覆盖日常高频的媒体播放、音量调节、演示翻页、主屏截屏回传与一键锁屏。

## 白名单动作表（共 11 项）

| 分类 | `action` 标识 | 电脑端行为 | 说明 |
| :--- | :--- | :--- | :--- |
| 媒体控制 | `media_prev` | `SendInput(VK_MEDIA_PREV_TRACK)` | 上一曲 |
| 媒体控制 | `media_play_pause` | `SendInput(VK_MEDIA_PLAY_PAUSE)` | 播放 / 暂停 |
| 媒体控制 | `media_next` | `SendInput(VK_MEDIA_NEXT_TRACK)` | 下一曲 |
| 音量控制 | `volume_down` | `SendInput(VK_VOLUME_DOWN)` | 音量减小 |
| 音量控制 | `volume_mute` | `SendInput(VK_VOLUME_MUTE)` | 静音切换 |
| 音量控制 | `volume_up` | `SendInput(VK_VOLUME_UP)` | 音量增大 |
| 演示 / PPT | `slide_prev` | `SendInput(VK_PRIOR)` | 上一页（PageUp） |
| 演示 / PPT | `slide_next` | `SendInput(VK_NEXT)` | 下一页（PageDown） |
| 演示 / PPT | `esc` | `SendInput(VK_ESCAPE)` | 退出全屏（Esc） |
| 屏幕与安全 | `screenshot_to_phone` | 主屏 BitBlt + WIC 编码 PNG，复用 `file.offer` 回传手机 | `lan_sync/remote_shots/` 仅保留最近 5 张 |
| 屏幕与安全 | `lock_screen` | `LockWorkStation()` | 手机端弹出二次确认弹窗后发送 |

## 协议报文格式

### 请求（手机 -> 电脑，经 AES-256-GCM 信封加密）

```json
{
  "type": "remote.action",
  "msgId": "uuid",
  "originDeviceId": "android-xxx",
  "originName": "Phone Model",
  "sentAtMs": 1766730000000,
  "payload": {
    "action": "media_play_pause"
  }
}
```

### 响应（电脑 -> 手机，经 AES-256-GCM 信封加密）

- 支持的动作：
```json
{
  "type": "ack",
  "msgId": "uuid",
  "ok": true,
  "action": "media_play_pause"
}
```
- 非白名单动作：
```json
{
  "type": "ack",
  "msgId": "uuid",
  "ok": false,
  "error": "unsupported_action"
}
```

## 安全与架构边界

1. **硬白名单校验**：仅接受上述 11 个固定字符串，绝不开放任意命令、脚本路径或自定义虚拟键码。
2. **仅限已配对加密通道**：复用 `LanSync` 现有 WebSocket 配对鉴权与 AES-256-GCM 加密。
3. **锁屏二次确认**：手机端点击「锁定电脑」必须先通过 `AlertDialog` 确认后才发送 `lock_screen`。
4. **离线不入队**：手机端未连接电脑时直接提示错误，不写入 `outbox`，防止重连后突然锁屏、切歌或截屏。
5. **模块拆分防膨胀**：遥控实现独立拆至 `src/clipboard/LanSyncRemote.{h,cpp}`，`LanSync.cpp` 仅增加轻量分发路由（总行数保持在 2500 行上限内）。
6. **日志与资源卫生**：全英文 `LOG_INFO`/`LOG_WARN`；GDI 句柄与 COM 初始化均使用 RAII 释放；局部 `ComPtr` 每个仅调用一次 `GetAddressOf()`。

## 修改文件清单

### 桌面端（`/mnt/d/project/Tools3000`）
- 新增：`docs/LAN_SYNC_REMOTE_CONTROL.md`
- 新增：`src/clipboard/LanSyncRemote.h`
- 新增：`src/clipboard/LanSyncRemote.cpp`
- 修改：`CMakeLists.txt`
- 修改：`src/clipboard/LanSync.cpp`
- 修改：`tests/unit/test_lan_sync.cpp`

### Android 端（`/mnt/d/project/Tools3000-Android`）
- 新增：`app/src/main/java/com/tools3000/android/feature/remote/RemoteControlScreen.kt`
- 新增：`app/src/test/java/com/tools3000/android/sync/RemoteActionProtocolTest.kt`
- 修改：`app/src/main/java/com/tools3000/android/sync/SyncProtocol.kt`
- 修改：`app/src/main/java/com/tools3000/android/sync/SyncEngine.kt`
- 修改：`app/src/main/java/com/tools3000/android/feature/devtools/ToolboxHubScreen.kt`
- 修改：`app/src/main/java/com/tools3000/android/ToolsAppShell.kt`

## 验证方式

1. 桌面端：行数检查、`git diff --check`、静态门禁（`check-logger.js` / `check-resilience.mjs` / `check-resource-hygiene.mjs` / `check-architecture-boundaries.mjs`）；Windows PowerShell 增量编译 `Tools3000Core`、`Tools3000`、`Tools3000Tests_Core` 并运行 `LanSyncTest.*`。
2. Android 端：`./gradlew testDebugUnitTest assembleDebug --no-daemon` 与 `git diff --check`。
