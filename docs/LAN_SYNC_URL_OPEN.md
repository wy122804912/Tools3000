# 手机端「URL 电脑秒开」（`url.open`）设计说明

## 背景与目标

手机端（`Tools3000-Android`）在剪贴板或扫码识别到 HTTP(S) 链接时，目前只能「发电脑」进入电脑剪贴板，用户仍需切到电脑浏览器手动粘贴打开。

本次在现有 `LanSync` AES-256-GCM 加密 WebSocket 通道上新增轻量指令 `url.open`，实现手机端一键在当前已连接的 Windows 电脑默认浏览器中打开链接。

## 协议报文格式

### 请求（手机 -> 电脑，经 AES-256-GCM 信封加密）

```json
{
  "type": "url.open",
  "msgId": "uuid",
  "originDeviceId": "android-xxx",
  "originName": "Phone Model",
  "sentAtMs": 1766670000000,
  "payload": {
    "url": "https://example.com/path?a=1"
  }
}
```

### 响应（电脑 -> 手机，经 AES-256-GCM 信封加密）

- 成功或 `WinUtils::openUrl` 返回结果：
```json
{
  "type": "ack",
  "msgId": "uuid",
  "ok": true
}
```
- 校验拒绝：
```json
{
  "type": "ack",
  "msgId": "uuid",
  "ok": false,
  "error": "invalid_url"
}
```

## 安全边界

1. **仅限已配对加密通道**：复用 `LanSync` 既有的配对鉴权与 AES-256-GCM 加密 WebSocket 会话。
2. **严格 URL 白名单校验**（`normalizeOpenUrl` + `isAllowedOpenUrl`）：
   - 仅裁剪首尾 ASCII 空白（`' '`, `'\t'`, `'\r'`, `'\n'`）；
   - 非空且长度不超过 `4096` 字节；
   - 拒绝任何控制字符（`< 0x20` 或 `0x7F`）、空白字符、反斜杠 `\`、双引号 `"`、尖括号 `<` / `>`；
   - 协议前缀（ASCII 忽略大小写）必须为 `http://` 或 `https://`，严格拒绝 `file:`、`javascript:`、`cmd.exe`、本地盘符路径及 UNC 路径；
   - authority 段去除可选 `:port` 后 host 必须非空（拒绝 `http://`、`https:///path`、`http://:80`）。
3. **隐私保护**：桌面端日志仅记录来源设备名与 `msgId`，不打印完整 URL（避免泄露 query 中的 token）。
4. **离线不入队**：手机端未连接电脑时直接提示错误，不写入 `outbox`，防止电脑重连后突然自动弹出旧网页。

## 修改文件清单

### 桌面端（`/mnt/d/project/Tools3000`）
- `docs/LAN_SYNC_URL_OPEN.md`
- `src/clipboard/LanSync.h`
- `src/clipboard/LanSync.cpp`
- `tests/unit/test_lan_sync.cpp`

### Android 端（`/mnt/d/project/Tools3000-Android`）
- `app/src/main/java/com/tools3000/android/sync/SyncProtocol.kt`
- `app/src/main/java/com/tools3000/android/sync/SyncEngine.kt`
- `app/src/main/java/com/tools3000/android/feature/clipboard/ClipboardScreen.kt`
- `app/src/main/java/com/tools3000/android/feature/qr/QrToolScreen.kt`
- `app/src/main/java/com/tools3000/android/ToolsAppShell.kt`
- `app/src/test/java/com/tools3000/android/sync/OpenUrlProtocolTest.kt`

## 验证方式

1. 桌面端增量编译 `Tools3000Core`、`Tools3000`、`Tools3000Tests_Core`；
2. 运行 `build\bin\Release\Tools3000Tests_Core.exe --gtest_filter=LanSyncTest.*`；
3. 运行 `node scripts/gates/run-static-gates.mjs` 与 `git diff --check`；
4. Android 端运行 `./gradlew testDebugUnitTest assembleDebug --no-daemon` 与 `git diff --check`。
