# 桌面端密码库「密码分类」与「多格式文件导入密码」设计说明

> 对齐手机端 `Tools3000-Android` 的统一规范文档 `docs/PASSWORD_VAULT_CATEGORY_IMPORT.md`，保证双端数据模型与导入格式 100% 一致。

## 1. 分类字段与向后兼容（`passwords.dpapi`）

- 在 `PasswordVault::Entry` 与 `passwords.dpapi` 外层 DPAPI 索引 JSON 中新增可选字符串字段 `category`（空串 `""` 表示「未分类」）。
- **向后兼容**：读取旧版无 `category` 字段的 `passwords.dpapi` 时默认按 `""` 处理，绝不破坏既有数据；写入新记录、修改分类或导入后自动持久化。
- **校验规则**：
  - 首尾 ASCII 空白自动裁剪；
  - UTF-8 字节长度 ≤ `64`；
  - 禁止包含 `\t`、`\r`、`\n`、`\0`；
  - 禁止包含对应条目的密码明文（`category.find(password) == npos`）。
- 预置快捷分类候选：`工作`、`生活`、`金融`、`社交`、`服务器`、`游戏`（可自由输入任意自定义分类）。

## 2. 双端统一文件导入解析器（`PasswordImportParser`）

- 模块：`src/clipboard/PasswordImportParser.{h,cpp}`（`ui -> clipboard` 仍仅通过 `ClipboardManager.h` 的 `PasswordSession` 访问，严守反依赖边界）。
- **安全上限**：单文件 ≤ `4 MiB`、单次最多 `5000` 条；读取文件前做重解析点检查；临时明文缓冲统一使用 `common::WipeString<char>` RAII 清零。
- **支持格式（自动识别，自动剥离 UTF-8 BOM）**：
  1. `Tools3000 JSON`（根对象含 `entries` 数组）
  2. `Bitwarden JSON`（根对象含 `items` 数组，自动解析 `folders` 的 `id -> name` 映射）
  3. `通用 JSON 数组`（`[...]`）
  4. `Chrome / Edge CSV`（含 `url` 与 `password` 表头，空标题回退域名并拼接用户名）
  5. `Bitwarden CSV`（含 `login_password` 表头，`folder` → 分类）
  6. `通用 CSV`（中英文表头别名自动匹配）
  7. `简单 CSV`（无表头 2 列 `描述,密码` 或 3 列 `分类,描述,密码`）
- **去重与脱敏**：
  - 按 `(description, matchTag)` 去重；重复计入 `duplicates`，非法计入 `invalid`；
  - 跳过原因最多记录 3 条且**严禁包含任何密码明文**；
  - 导入预览展示格式、数量、脱敏跳过原因与前 5 条中的描述和分类，隐藏项不展示；
  - 零新增不写盘；有新增时一次性原子 `commit` 并刷新 `publishFilter()` 剪贴板防泄露索引。

## 3. UI、进程外文件选择器与规范合规

- `PasswordDialog` 新增：
  - 顶部 `导入` 按钮（先经 Windows Hello / 账户验证，1 小时免验有效期内免弹窗）与分类筛选下拉框 `IDC_PW_CAT_FILTER`；
  - 新建 / 转入页新增分类可编辑下拉框 `IDC_PW_CAT_EDIT`；
  - 列表项左侧显示描述、右侧以圆角主题色胶囊自绘分类徽章。
- 文件选择复用 `tools3000::core::OutOfProcessFileDialog::pickOpenFile`，在短命 Worker 子进程中弹出对话框，主进程保持 0 CLR / Shell 扩展污染，符合 `Rule-H1-InprocShellLoader`。
- 新增日志全部使用英文，符合 `check-logger.mjs`。

### 桌面密码库多选删除

列表中按住 Ctrl 单击可逐项选择或取消，按住 Shift 单击可连续选择。列表获得焦点后按 Ctrl+A 选中当前筛选结果，未列出的记录不参与删除。多选时仅允许对所选条目执行删除，点击「删除」或按 Delete 后核对数量并确认。整批沿用密码库验证和备份策略，一次性保存。删除成功后不自动选择下一条。

## 4. 修改文件清单

- 新增：`docs/DESKTOP_PASSWORD_VAULT_CATEGORY_IMPORT.md`
- 新增：`src/clipboard/PasswordImportParser.h`
- 新增：`src/clipboard/PasswordImportParser.cpp`
- 修改：`src/clipboard/PasswordVault.h`
- 修改：`src/clipboard/PasswordVault.cpp`
- 修改：`src/clipboard/ClipboardManager.h`
- 修改：`src/clipboard/PasswordClipboard.cpp`
- 修改：`CMakeLists.txt`
- 修改：`src/resource.h`
- 修改：`src/Tools3000.rc`
- 修改：`src/ui/PasswordDialogStyle.h`
- 修改：`src/ui/PasswordDialogStyle.cpp`
- 修改：`src/ui/PasswordDialog.cpp`
- 修改：`tests/unit/test_password_vault.cpp`

## 编辑条目

选中记录后点击「编辑条目」。描述和分类会自动填入，密码不会显示。可以选择已有分类、输入新分类或清空分类。保存时保留密码及置顶、隐藏状态。已开启自动备份时，一次修改只生成一份快照。取消或未改变内容时不写入。

## 手动置顶与隐藏

选中密码库条目后，点击底部的「置顶」或「隐藏」，再次点击可取消。置顶会解除隐藏，隐藏会取消置顶。在分类下拉框选择「已隐藏」可找回隐藏的条目。隐藏仅用于整理列表，密码使用仍需通过原有系统验证。已开启自动备份时，这些操作也会生成新快照。

## 手机导入字段

密码库 → 导入，选择 UTF-8 CSV 或 JSON。通用 CSV 例子（虚构数据）：

```csv
分类,描述,账号,密码,置顶,隐藏
工作,测试站点,demo,example-only,是,否
```

支持 pinned / favorite / fav / 置顶 / 收藏，以及 hidden / archived / 隐藏。CSV 的 1、true、yes、y、是表示启用。隐藏优先于置顶，隐藏项只在「已隐藏」中显示，普通列表中置顶项排在前面。导入时已有重复记录保持原状态。加密的 .t3kvault 文件请用「备份与恢复 → 从文件恢复」。
