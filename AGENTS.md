# Tools3000 个人增强版协作指南

适用于本仓库。示例使用本机 Windows x64、PowerShell 7 和 VS 2022 Build Tools。换机器时先调整路径和工具链。用中文沟通、说明验证结果和编写提交说明。

## 开始开发

- 在仓库根执行 `git status -sb`、`git remote -v`、`git log -1 --oneline`，核对当前分支、跟踪关系和未提交修改。不要公开包含凭据的远端地址。
- Rust 迁移分支为 `migration/personal-rust`，旧版 `feat/developer-toolbox` 留作回退。`origin` 指向 `wy122804912/Tools3000`，`upstream` 指向 `yuan278501381/Tools3000`。先核实实际值。用 `git fetch --no-tags origin` 更新引用，检查分叉。用户要求同步原版时再抓取 upstream，核对其默认分支，审阅差异后合入个人分支。保护本地修改，不强推，不向上游推送。
- 按任务查阅 `.agents/rules/agent.md`、`.agents/PROJECT_MEMORY.md` 相关段落。上游发布和安装流程与本 Fork 有差异，保留个人版的便携数据目录、独立更新源及版本后缀。只改相关文件，不顺带升级依赖、清缓存或全仓格式化。
- 分开处理开发、替换本机程序、推送和发布。只执行用户授权的步骤，已明确授权的连续完成。以下命令分段执行，检查每步退出码，失败先定位原因，避免拿旧产物继续部署。

## 代码入口和回归重点

| 改动 | 优先检查 |
| --- | --- |
| 模块、快捷键、设置 | `crates/t3k-app`、`src/ui_shared/settings_model`、`src/ui_gpui/gpui_host/src/views`。核对默认值、配置兼容、IPC、设置搜索、模块目录及 16 语言词典。 |
| 开发工具箱 | `src/ui_gpui/gpui_host/src/views/dev_toolbox`。沿用 GPUI 和现有 engine、history，耗时工作移出 UI 线程。验证结果选择复制、历史去重、置顶、备注搜索和 Esc。恢复 cURL 历史不得自动发送请求。 |
| 剪贴板 | `src/clipboard`、`crates/t3k-clipboard`。同步检查 GPUI 和主程序的 RPC 契约以及 crates/t3k-app/src/vault。保留清空搜索开关、置顶颜色、密码仅显示描述及防止明文重新采集。 |
| 便携版与同步 | 保护本机 data。用隔离目录和虚构数据模拟双端，覆盖新增、去重、备注、置顶和删除开关。同步默认关闭，独立核对剪贴板、JSON、编码和 cURL。密码库、密码生成器结果及文件路径不得上传。 |
| 更新与搜索 | `crates/t3k-update/src/personal.rs`、GPUI 关于页、`crates/t3k-service` 与搜索插件。只接受个人仓库对应版本的便携包。验证服务按需启动。 |

## 本机增量编译

在 Windows x64、MSVC、Windows SDK、Rust 环境运行。使用工作区 Cargo.lock 和 target\release，依赖缓存齐全后可加 --offline。不要执行会清理目录的部署脚本操作本机运行目录。

~~~powershell
$env:CARGO_BUILD_JOBS = 4
foreach ($pkg in @('t3k-app','tools3000_gpui_host','t3k-overlay-host','t3k-media-worker','t3k-service','tools3000_picasa_viewer','tools3000_cli')) {
    $params = @('build','--release','--locked','-p',$pkg)
    if ($pkg -like 't3k-*') { $params += @('--features','prod-namespace') }
    cargo @params
    if ($LASTEXITCODE) { throw "编译失败 $pkg" }
}
~~~

## 验证与本机替换

单独 PowerShell 会话设置 TOOLS3000_TEST_MODE=1，TOOLS3000_DATA_ROOT 和 TOOLS3000_DATA_DIR 指向同一全新临时目录。使用合成数据，不得读取真实历史、密码或连接实际同步目录。

~~~powershell
cargo test --release --locked -p t3k-app -p tools3000_clipboard_rs -p tools3000_gpui_host -p t3k-update -- personal_tests vault:: lan:: drive dev_toolbox dev_preview:: password
if ($LASTEXITCODE) { throw '回归失败' }
.\target\release\Tools3000.exe --probe-startup --namespace Tools3000RustDeployProbe
~~~

经用户明确要求替换后，核对 D:\project\Tools3000-run，正常退出该路径程序，备份旧程序和完整 data 到项目外受保护目录。只按清单更新程序及静态资源，保留 portable.flag 和整个 data（含 config、clipboard、工具箱、局域网配对和同步状态）。禁止镜像删除。首次实机验证配置、快捷键、普通历史、密码验证、手机配对及同步，失败时停止并保留两份数据供回退。

## Windows x64 便携包

按 deploy.ps1 的七个 exe 白名单及 resources、i18n\locales、LICENSE、LICENSE-EXCEPTION.md、VERSION 在独立空暂存目录打包，增加 portable.flag。不得包含 data、日志、个人配置、凭据或旧版二进制。运行 scripts\verify-version.ps1，解压到临时目录执行探针。版本取 crates/t3k-update/src/constants.rs 的 CURRENT_APP_VERSION，压缩包名 Tools3000-v<版本>-win-x64-portable.zip。个人公钥固定在 crates/t3k-update/src/personal.rs 中。签名私钥由发布机当前 Windows 账号的 DPAPI 保护，禁止复制到仓库、运行目录或发布包。签名工具仅供发布使用。将 $out 设为仅包含本次已验证 ZIP 的独立发布目录，然后执行以下命令。缺少密钥或验签失败时停止发布，不要自动换钥。

~~~powershell
cargo run --release --locked -p t3k-update --example personal_release -- sign $out
if ($LASTEXITCODE) { throw "签名失败" }
cargo run --release --locked -p t3k-update --example personal_release -- verify $out
if ($LASTEXITCODE) { throw "签名或包摘要验证失败" }
~~~

## 提交和发布

- 显式暂存本次文件，审阅 `git diff --cached` 并执行 `git diff --cached --check`。不使用 `git add .`。推送后核对远端分支 SHA。
- GitHub 操作参考全局 `$github-cli` 技能。发布目标为 `wy122804912/Tools3000`。检查自动工作流和标签，草稿绑定已推送的完整提交 SHA，上传便携 ZIP、SHA256SUMS.txt 和 SHA256SUMS.txt.sig。回下载三份文件到独立目录，运行上述 verify 校验。超时先检查远端资产，避免覆盖或重复发布。
- 校验资产名、大小和摘要后再正式发布。需要应用内更新时确认 GitHub Latest 指向本版，验证匿名下载与更新器识别。不要调用上游生产发布、签名或自动安装流程。
- 交付时说明修改范围、测试结果、未验证项、本机替换状态、提交与推送状态。发布后附 Release 链接和校验值。
