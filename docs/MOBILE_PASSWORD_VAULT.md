# 手机版独立密码库与可选自动备份到电脑（`MOBILE_PASSWORD_VAULT`）设计说明

## 1. 架构定位与安全原则

1. **双端密码库相互独立**：手机版密码库与桌面端 `passwords.dpapi` 在数据模型、加密密钥与存储路径上完全隔离，原则上互不合并，绝不进入剪贴板同步通道或第三方云同步通道。
2. **默认零自动上传**：手机密码库默认仅存储在手机本地加密文件中；仅当用户显式开启「自动备份到电脑」开关后，才通过已配对的 LAN Sync 加密通道将备份推送到电脑。
3. **仅存密文与最小摘要**：手机端本地与电脑端备份文件均使用系统级硬件/用户加密（手机端 Android Keystore AES-256-GCM；电脑端 Windows DPAPI），绝不落盘明文密码或描述；电脑端 `meta.json` 仅保留非敏感摘要。

## 2. 手机本地加密与防泄露模型

- **独立存储文件**：`<filesDir>/vault/passwords.vault`（不修改 Room 数据库 schema，避免触发 `fallbackToDestructiveMigration()` 导致用户已配对设备与剪贴板历史丢失）。
- **独立密钥别名**：Android Keystore 独立 AES-256-GCM 密钥 `tools3000_mobile_vault_key`，密文前缀 `ks-vault:v1:<ivB64>:<ctB64>`。
- **双层封装与锁定态零明文**：外层信封保护索引、描述、排序、`matchKey` 与每条记录的 `matchTag`；每条密码本体 `encryptedSecret` 独立加密保存，锁定态仅解密外层索引，绝不解密任何密码明文。
- **锁定态剪贴板过滤**：计算与桌面端一致的 `\r\n` → `\n` 归一化 + HMAC-SHA256 64 位小写 hex `matchTag`；在读取系统剪贴板、窗口获焦检测、推送剪贴板到电脑（`sendClipboardText`）前拦截受保护文本；损坏文件 fail-closed（拒绝写入且过滤返回 `true`）。
- **防截屏与敏感剪贴板清理**：进入密码库页面时设置 `FLAG_SECURE`，退出即清除并销毁内存中所有已展开的明文；复制密码时标记 `EXTRA_IS_SENSITIVE = true`，30 秒后核对当前剪贴板 SHA-256 匹配则自动清空。

## 3. 手机通行证与 1 小时免重复验证租期

- 对齐桌面端 `PasswordAccess` 设计：
  - 基于单调时钟 `SystemClock.elapsedRealtime()` 计算绝对 60 分钟租期（`60 * 60 * 1000` ms），读取租期**绝不续期**。
  - 维护 `generation` 代际计数器，点击「立即锁定」或关闭开关后立即自增，废弃所有未完成的认证回调，杜绝竞态。
  - 支持「1 小时内免重复验证」开关（默认开启）；关闭后每次查看、复制、新建、编辑、删除密码均需重新验证手机通行证。
- 认证方式（零新增依赖）：
  - 先检查 `KeyguardManager.isDeviceSecure`；未设置锁屏凭据时返回 `NotConfigured` 并提示用户前往系统设置开启。
  - Android 11+（API 30+）：`android.hardware.biometrics.BiometricPrompt` + `BIOMETRIC_WEAK | DEVICE_CREDENTIAL`。
  - Android 10（API 29）：`BiometricPrompt.Builder.setDeviceCredentialAllowed(true)`。
  - Android 8–9（API 26–28）：`KeyguardManager.createConfirmDeviceCredentialIntent`。

## 4. 可选自动备份到电脑与恢复协议

复用现有 LAN Sync HMAC-SHA256 请求签名鉴权与 AES-256-GCM 应用层加密信封（12B IV + 16B Tag，空 AAD）：

| 接口 | 方向 | 请求/响应 | 说明 |
| :--- | :--- | :--- | :--- |
| `POST /api/v1/vault/backup` | 手机 → 电脑 | 请求体为加密 JSON 信封（上限 4 MiB）；返回明文 JSON 摘要 | 校验备份结构、DPAPI 加密落盘 `latest.dpapi` 并归档历史快照（保留最近 5 份） |
| `GET /api/v1/vault/backups` | 手机 → 电脑 | 响应体为加密 JSON 信封 | 返回电脑端 `mobile_vault_backups/*/meta.json` 列表（按备份时间倒序） |
| `GET /api/v1/vault/backup/<id>` | 手机 → 电脑 | 响应体为加密 JSON 信封（`<id>` 可为 `self`） | 从 DPAPI 解密并经 AES-256-GCM 回传手机；手机支持合并/覆盖恢复 |

- **电脑端目录布局**：`<dataRoot>/lan_sync/mobile_vault_backups/<safeDeviceId>/`
  - `latest.dpapi`：最新一份 DPAPI 加密备份
  - `history/backup_<ms>_r<rev>.dpapi`：最多保留最近 5 份历史快照
  - `meta.json`：非敏感摘要（`version`、`deviceId`、`deviceName`、`revision`、`entryCount`、`updatedAtMs`、`backedUpAtMs`、`payloadSha256`）
- **离线待传暂存**：手机开启自动备份但当前未连接电脑时，将备份用本机 Keystore 暂存到 `<filesDir>/vault/pending_backup.seal`；重连电脑握手完成后静默补推并清除暂存文件；用户关闭自动备份时立即清除暂存文件。

## 5. 修改文件清单

### 桌面端（`/mnt/d/project/Tools3000`）
- 新增：`docs/MOBILE_PASSWORD_VAULT.md`
- 新增：`src/clipboard/LanSyncVaultBackup.h`
- 新增：`src/clipboard/LanSyncVaultBackup.cpp`
- 修改：`src/clipboard/LanSync.cpp`
- 修改：`CMakeLists.txt`
- 修改：`tests/unit/test_lan_sync.cpp`

### 手机端（`/mnt/d/project/Tools3000-Android`）
- 新增：`app/src/main/java/com/tools3000/android/feature/vault/MobilePasswordAccess.kt`
- 新增：`app/src/main/java/com/tools3000/android/feature/vault/VaultCrypto.kt`
- 新增：`app/src/main/java/com/tools3000/android/feature/vault/PasswordVaultModels.kt`
- 新增：`app/src/main/java/com/tools3000/android/feature/vault/PasswordVaultStore.kt`
- 新增：`app/src/main/java/com/tools3000/android/feature/vault/DeviceAuthHelper.kt`
- 新增：`app/src/main/java/com/tools3000/android/feature/vault/PasswordVaultScreen.kt`
- 修改：`app/src/main/java/com/tools3000/android/data/prefs/SettingsDataStore.kt`
- 修改：`app/src/main/java/com/tools3000/android/data/AndroidClipboardHelper.kt`
- 修改：`app/src/main/java/com/tools3000/android/Tools3000App.kt`
- 修改：`app/src/main/java/com/tools3000/android/sync/SyncProtocol.kt`
- 修改：`app/src/main/java/com/tools3000/android/sync/SyncEngine.kt`
- 修改：`app/src/main/java/com/tools3000/android/feature/devtools/ToolboxHubScreen.kt`
- 修改：`app/src/main/java/com/tools3000/android/feature/clipboard/ClipboardScreen.kt`
- 修改：`app/src/main/java/com/tools3000/android/ToolsAppShell.kt`
- 修改：`app/src/main/java/com/tools3000/android/feature/settings/SettingsScreen.kt`
- 新增：`app/src/test/java/com/tools3000/android/feature/vault/MobilePasswordAccessTest.kt`
- 新增：`app/src/test/java/com/tools3000/android/feature/vault/PasswordVaultStoreTest.kt`
- 新增：`app/src/test/java/com/tools3000/android/feature/vault/VaultBackupProtocolTest.kt`

## 6. 验证命令

- 手机端：
  - `git diff --check && ./gradlew testDebugUnitTest assembleDebug --no-daemon --offline`
- 桌面端：
  - `git diff --check && wc -l src/clipboard/LanSync.cpp src/clipboard/LanSyncVaultBackup.h src/clipboard/LanSyncVaultBackup.cpp && node scripts/gates/run-static-gates.mjs`
  - Windows PowerShell 增量编译 `Tools3000Core`、`Tools3000`、`Tools3000Tests_Core` 并执行 `--gtest_filter=LanSync*.*:Password*.*`
