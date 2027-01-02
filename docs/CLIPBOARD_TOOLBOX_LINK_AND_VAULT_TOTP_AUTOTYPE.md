# 剪贴板与开发工具箱联动及密码库 TOTP / Auto-Type 设计说明

> 基线版本：`v1.7.26-custom.1`（`migration/personal-rust`）
> 设计原则：复用现有机制、最小改动、零新增第三方依赖、严守密码库零明文外泄与 cURL 不自动发送红线。

---

## 一、功能 1：剪贴板与开发工具箱一键联动

### 1.1 目标与痛点
当前剪贴板详情面板已支持本地格式预览（`dev_preview.rs`），且剪贴板多选两条记录已通过 `diffItems` -> `dev_toolbox_pending_diff.json` 联动到开发工具箱的文本对比。但针对单条文本（如 JSON、cURL、JWT/Bearer、Unix 时间戳、Cron、编码文本、普通文本），用户仍需手动复制后再切到开发工具箱粘贴并切换标签页。

本功能打通“从剪贴板单条记录一键送入开发工具箱对应工具打开”的闭环：
- 剪贴板详情面板快捷栏与条目右键菜单均提供「在开发工具箱打开」入口；
- 自动嗅探内容类型并精准切换到对应工具（若未命中特定格式则回退到当前已启用的首个文本类工具）；
- 若开发工具箱未开启或对应工具已关闭，沿用 `diffItems` 的轻提示与容错策略，不崩溃、不越权；
- 严格禁止受密码库保护的文本通过该通道写入临时文件或送入开发工具箱。

### 1.2 架构与数据流（复用 `pending_diff` 交接模式）
1. **剪贴板 UI 触发**：
   - `src/ui_gpui/gpui_host/src/views/clipboard/overlays.rs`：文本类条目的右键菜单增加「在开发工具箱打开」动作 `openInToolbox`；
   - `src/ui_gpui/gpui_host/src/views/clipboard/detail_pane.rs`：文本详情区快捷操作条增加「工具箱」按钮，点击触发 `openInToolbox`；
   - `src/ui_gpui/gpui_host/src/views/clipboard/actions.rs`：处理 `openInToolbox`，发送 `emit_clipboard_action("openInToolbox", json!({"id": id}))`。
2. **宿主安全校验与交接**：
   - `crates/t3k-app/src/clipboard_ui_bridge/inbound_events.rs`：将 `"openInToolbox"` 路由到 `crate::personal::clip_action`；
   - `crates/t3k-app/src/personal.rs`：
     - 校验开发工具箱已启用（`enabled(cfg)`）；
     - 校验剪贴板条目存在、类型为 `text` 或 `color`、未删除、未被 `mgr.is_protected(text)` 拦截、体积 `<= 10 MiB`；
     - 原子写入 `data_dir/dev_toolbox_pending_open.json`（字段：`text`、`tool` 默认 `"auto"`、`label`、`createdAtMs`）；
     - 隐藏剪贴板窗口并调用 `open(coord)` 唤起或前置开发工具箱（启动失败时自动清理临时文件）。
3. **开发工具箱消费与精准路由**：
   - `src/ui_gpui/gpui_host/src/views/dev_toolbox/engine/clip_detect.rs`：
     - 扩展 `detect_for_open(raw)`：优先复用现有嗅探（`cURL` -> `Tool::Curl`、标准 JSON -> `Tool::Json`、JWT/Bearer -> `Tool::Token`、10/13 位时间戳 -> `Tool::Time`、Cron -> `Tool::Cron`），并补充转义 JSON -> `Tool::Json`、URL 编码/Base64 片段 -> `Tool::Text`、默认文本回退 `Tool::Text`；
   - `src/ui_gpui/gpui_host/src/views/dev_toolbox/mod.rs`：
     - 新增 `PendingOpenPayload`、`read_and_consume_pending_open(&root)` 与 `apply_pending_open(payload, w, cx)`；
     - 在启动初始化及 1 秒后台轮询中同步消费 `dev_toolbox_pending_open.json`（与 `pending_diff` 并行）；
     - 按目标工具将内容填充到对应输入控件：
       - `Tool::Cron` -> `backend.cron_input` 并解析预览；
       - `Tool::Regex` -> `backend.regex_text`；
       - `Tool::BackendConvert` -> `backend.convert_input`；
       - `Tool::Json` / `Tool::Token` / `Tool::Time` / `Tool::Text` / `Tool::Qr` / `Tool::Delimiter` / `Tool::Curl` -> 主编辑器 `editor`（自动跳过大文件内存溢出）；
       - **安全红线**：落入 `Tool::Curl` 时仅填充输入框并清空旧响应，**绝不自动发送 HTTP 请求**，且送入预览不自动污染历史记录。

---

## 二、功能 3：密码库内置 TOTP（2FA）与 Auto-Type 安全自动键入

### 2.1 目标与安全红线
1. **内置 TOTP（RFC 6238）**：
   - 为密码库条目支持可选的 2FA 密钥（兼容裸 Base32 密钥与标准 `otpauth://totp/...` URI，支持 `SHA1` / `SHA256` / `SHA512`、`6/8` 位、`period` 默认 30 秒）；
   - TOTP 密钥仅在主进程（`t3k-app`）经 DPAPI 加密持久化于 `passwords.dpapi`，**绝不将 TOTP 密钥或密码明文传给 GPUI 子进程**；
   - 仅在通过 Windows 认证解锁后，主进程按需返回当前 6/8 位动态验证码和剩余有效秒数供界面展示；
   - 复制 TOTP 时复用 `vault::clipboard::copy`（带防监控/防云剪贴板/30 秒自动清空标记），确保验证码不落入普通剪贴板历史。
2. **Auto-Type 安全自动键入**：
   - 支持为条目保存可选的 `username`（账号），老条目未填账号也完全可用；
   - 打开密码库前捕获前台目标窗口 `HWND`；用户触发「键入密码」「键入账号+密码」「键入验证码」时：
     - 校验目标窗口有效且不是当前进程/密码库窗口；
     - 先隐藏/关闭密码库窗口并将焦点切回目标窗口，等待目标窗口获焦且修饰键释放（超时即安全中止，绝不盲打到错误窗口）；
     - 通过 Win32 `SendInput`（`KEYEVENTF_UNICODE` + `T3K` 内部合成签名 `0x54334B42`，绕开输入法中英文干扰且不触发 Tools3000 自身键盘钩子与按键统计）直接键入文本，全程**零经过系统剪贴板**；
     - 发送完成后立即零化内存缓冲。

### 2.2 数据模型与向后兼容
- `crates/t3k-app/src/vault/mod.rs` 的 `Entry` 新增字段（均带 `#[serde(default, skip_serializing_if = "String::is_empty")]`，100% 兼容已有 `passwords.dpapi`）：
  - `username: String`（可选登录账号，用于 `账号 + Tab + 密码` 自动键入，校验不含控制字符且不包含密码明文）；
  - `totp_encrypted: String`（可选，DPAPI 加密后的规范化 TOTP 配置字符串）。
- `crates/t3k-app/src/vault/import.rs` & `archive.rs`：
  - `Item` 新增 `#[serde(default, skip_serializing_if = "String::is_empty")] pub username: String` 与 `pub totp: String`（在 `Drop` 中同步 `zeroize()`）；
  - 加密备份/恢复（`T3KVAULT v1`）完整保留 `username` 与 `totp`；CSV/JSON 导入自动识别常见 `totp`/`otp`/`otpauth`/`login_totp`/`2fa` 列；
  - 老备份文件缺少新字段时自动缺省为空，零破坏兼容。

### 2.3 模块拆分与 IPC 契约（匿名管道）
1. `crates/t3k-app/src/vault/totp.rs`（新增）：
   - 纯 Rust RFC 3548 Base32 解码 + `otpauth://totp/...` 解析与规范化校验；
   - RFC 6238 TOTP 生成（基于已有 `hmac`、`sha1_smol`、`sha2`，零新依赖），返回 `TotpCode { code, remaining_secs, period }`；
   - 单元测试覆盖 RFC 6238 官方测试向量、Base32 容错、非法 URI 拒绝、零化清理。
2. `crates/t3k-app/src/vault/autotype.rs`（新增）：
   - `capture_target_window()` / `resolve_target_window(vault_hwnd)`；
   - `type_segments(target_hwnd, vault_hwnd, &[Segment])`（支持 `Text(&str)` 与 `Tab` 键）；
   - 单元测试覆盖 UTF-16 代理对切分、换行过滤、安全拒绝无效句柄。
3. `crates/t3k-app/src/vault/dialog.rs`（最小扩展）：
   - `Row` 元数据新增 `username: String`、`hasTotp: bool`；
   - `Request` 新增 `username: String`、`totp: String`、`clearTotp: bool`（`totp` 在 `Drop` 中 `zeroize()`）；
   - 新增操作：
     - `"totpCodes"`（需已解锁，返回 `codes: [{ id, code, remainingSecs, period }]`）；
     - `"copyTotp"`（校验授权后生成当前码并安全写入受保护剪贴板）；
     - `"typePassword"` / `"typeLogin"` / `"typeTotp"`（校验授权后关闭窗口并向原目标窗口执行 Auto-Type）。
4. `src/ui_gpui/gpui_host/src/views/vault/{mod.rs, browse.rs, forms.rs}`：
   - 表单新增「账号（可选）」与「2FA 密钥 / otpauth://（可选，编辑时留空保持不变）」输入框及编辑态「清除 2FA」切换；
   - 列表行：
     - 展示账号副标题（如有）；
     - 有 TOTP 时展示实时 6 位验证码与剩余秒数胶囊（已解锁后每秒刷新，点击即安全复制 TOTP；未解锁时显示「2FA」徽章，点击触发授权并复制）；
     - 行操作按钮增加「键入密码」（`keyboard`），有账号时支持一键「键入账号+密码」（`log-in`）。

---

## 三、修改文件清单与验证计划

### 3.1 预计改动文件
- 功能 1：
  - `crates/t3k-app/src/clipboard_ui_bridge/inbound_events.rs`
  - `crates/t3k-app/src/personal.rs`
  - `src/ui_gpui/gpui_host/src/views/clipboard/actions.rs`
  - `src/ui_gpui/gpui_host/src/views/clipboard/detail_pane.rs`
  - `src/ui_gpui/gpui_host/src/views/clipboard/overlays.rs`
  - `src/ui_gpui/gpui_host/src/views/dev_toolbox/engine/clip_detect.rs`
  - `src/ui_gpui/gpui_host/src/views/dev_toolbox/mod.rs`
- 功能 3：
  - `crates/t3k-app/src/vault/totp.rs`（新增）
  - `crates/t3k-app/src/vault/autotype.rs`（新增）
  - `crates/t3k-app/src/vault/mod.rs`
  - `crates/t3k-app/src/vault/import.rs`
  - `crates/t3k-app/src/vault/archive.rs`
  - `crates/t3k-app/src/vault/dialog.rs`
  - `src/ui_gpui/gpui_host/src/views/vault/mod.rs`
  - `src/ui_gpui/gpui_host/src/views/vault/browse.rs`
  - `src/ui_gpui/gpui_host/src/views/vault/forms.rs`

### 3.2 验证计划
1. 隔离模式单测（`TOOLS3000_TEST_MODE=1` + 独立临时数据目录）：
   - `clip_detect` 扩展嗅探与 `PendingOpenPayload` 消费/不自动发送 cURL 单测；
   - `vault::totp` RFC 6238 测试向量、`otpauth://` 解析与 Base32 容错单测；
   - `vault::autotype` 序列构造与安全目标校验单测；
   - `vault` 旧版 `passwords.dpapi` 与 `T3KVAULT v1` 向后兼容单测；
   - 全量 `AGENTS.md` 回归测试套件。
2. 增量编译验证 `t3k-app` 与 `tools3000_gpui_host` 零错误、无新增编译警告。

---

## 四、后续交互微调（v1.7.26-custom.3）

1. **移除剪贴板顶栏「清空历史」按钮**：
   - 删除 `header_bars.rs` 顶栏右侧的清空历史图标按钮及二段确认按钮，消除密码库图标旁误触风险（单条/批量删除、回收站与设置页清理均保持不变）；
   - `header_bars.rs` 与 `clipboard/mod.rs` 传入 `has_clearable = false` 对齐顶栏宽度预算，保留原 `clip-vault` 密码库入口。
2. **新增密码库全局快捷键（`Open Password Vault`，默认 `Ctrl+Alt+P`）**：
   - `crates/t3k-app/src/personal.rs`、`runtime_wiring.rs`、`settings_compat_rpc.rs` 与 `src/ui_shared/settings_model/src/catalog.rs` 接入 `Open Password Vault` 全局热键，可在「快捷键一览」自由修改或解绑；
   - 按 `Ctrl+Alt+P` 直接捕获当前前台窗口并呼出密码库，与 Auto-Type 自动键入无缝衔接。
