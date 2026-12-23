# Tools3000 个人增强版协作指南

适用于本仓库。示例使用本机 Windows x64、PowerShell 7 和 VS 2022 Build Tools。换机器时先调整路径和工具链。用中文沟通、说明验证结果和编写提交说明。

## 开始开发

- 在仓库根执行 `git status -sb`、`git remote -v`、`git log -1 --oneline`，核对当前分支、跟踪关系和未提交修改。不要公开包含凭据的远端地址。
- 本机个人分支为 `feat/developer-toolbox`。`origin` 指向 `wy122804912/Tools3000`，`upstream` 指向 `yuan278501381/Tools3000`。先核实实际值。用 `git fetch --no-tags origin` 更新引用，检查分叉。用户要求同步原版时再抓取 upstream，核对其默认分支，审阅差异后合入个人分支。保护本地修改，不强推，不向上游推送。
- 按任务查阅 `.agents/rules/agent.md`、`.agents/PROJECT_MEMORY.md` 相关段落。上游发布和安装流程与本 Fork 有差异，保留个人版的便携数据目录、独立更新源及版本后缀。只改相关文件，不顺带升级依赖、清缓存或全仓格式化。
- 分开处理开发、替换本机程序、推送和发布。只执行用户授权的步骤，已明确授权的连续完成。以下命令分段执行，检查每步退出码，失败先定位原因，避免拿旧产物继续部署。

## 代码入口和回归重点

| 改动 | 优先检查 |
| --- | --- |
| 模块、快捷键、设置 | `src/core`、`src/ui_shared/settings_model`、`src/ui_gpui/gpui_host/src/views`。核对默认值、配置兼容、IPC、设置搜索、模块目录及 16 语言词典。 |
| 开发工具箱 | `src/ui_gpui/gpui_host/src/views/dev_toolbox`。沿用 GPUI 和现有 engine、history，耗时工作移出 UI 线程。验证结果选择复制、历史去重、置顶、备注搜索和 Esc。恢复 cURL 历史不得自动发送请求。 |
| 剪贴板 | `src/clipboard`、`src/clipboard_ui`。同步检查 C++ 与 Rust FFI 契约。保留清空搜索开关、置顶颜色、密码仅显示描述及防止明文重新采集。 |
| 便携版与同步 | 保护本机 data。用隔离目录和虚构数据模拟双端，覆盖新增、去重、备注、置顶和删除开关。同步默认关闭，独立核对剪贴板、JSON、编码和 cURL。密码库、密码生成器结果及文件路径不得上传。 |
| 更新与搜索 | `src/core/update/UpdateChecker.cpp`、GPUI 关于页、`src/service` 与搜索插件。只接受个人仓库对应版本的便携包。验证服务按需启动。 |

## 本机增量编译

使用现有 Release 缓存。`build`、`target`、`vcpkg_installed` 是中间目录。`D:\project\Tools3000-build-tools` 保存外部工具、离线依赖、日志和备份。日常运行目录只有 `D:\project\Tools3000-run`，不要为每次编译创建新运行目录。

```powershell
Set-Location D:\project\Tools3000
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true  # PowerShell 7.3+
$tools = 'D:\project\Tools3000-build-tools'
$run = 'D:\project\Tools3000-run'
$bin = Join-Path $PWD 'build\bin\Release'
$rust = Join-Path $PWD 'target\release'
$cmake = (Select-String '^CMAKE_COMMAND:INTERNAL=' build\CMakeCache.txt).Line.Split('=',2)[1]
& $cmake --version
cargo --version
rustc -Vv
node --version
$env:CARGO_HOME = "$tools\cargo-offline"
cargo metadata --locked --offline --format-version 1 --no-deps | Out-Null
```

- 在开发用 PowerShell 会话中设置变量。现有 `cargo-offline\config.toml` 指向 `vendor`。若离线依赖不齐，按 Cargo.lock 补齐并核验，或使用可联网的正常 Cargo 环境并去掉 `--offline`，保留 `--locked`。本机 x64 不额外传 `--target`。复用 `.cargo/config.toml`。
- 上例读取已有 CMake 缓存。首次配置或缓存路径失效时，从 VS 2022 开发者环境用 `Get-Command cmake` 定位并设置 `$cmake`，确认 MSVC、Windows SDK、vcpkg 和本机 overlay 齐全，再执行下方配置。正常增量构建跳过这一步。

```powershell
& $cmake -S . -B build -G 'Visual Studio 17 2022' -A x64 `
  "-DCMAKE_TOOLCHAIN_FILE=$tools\vcpkg\scripts\buildsystems\vcpkg.cmake" `
  "-DVCPKG_OVERLAY_TRIPLETS=$tools\release-triplet" `
  "-DVCPKG_INSTALLED_DIR=$PWD\vcpkg_installed" -DVCPKG_TARGET_TRIPLET=x64-windows
```

按改动选择下列目标。发布时构建全部交付组件。共享配置、FFI、插件接口变更时同时重建相关调用方。

```powershell
cargo build --release --locked --offline -p tools3000_gpui_host
cargo build --release --locked --offline -p tools3000_clipboard_ui
cargo build --release --locked --offline -p tools3000_cli -p tools3000_window_kit -p tools3000_picasa_viewer
& $cmake --build build --config Release --parallel 4 --target Tools3000Core Tools3000 Tools3000_Service
& $cmake --build build --config Release --parallel 4 --target Plugin_Capture Plugin_DialogEnhancer Plugin_Gesture Plugin_Keycast Plugin_Search
```

以 `$bin` 中的 Tools3000.exe、Tools3000Core.dll、Tools3000_Service.exe、plugins 和生成资源为准。以 `$rust` 中的 Tools3000_GpuiHost.exe、Tools3000_ClipboardUi.dll、tools3000-cli.exe、Tools3000_WindowKit.exe、Tools3000_Picasa_Viewer.exe 为准。尤其要单独核对服务和剪贴板 DLL，避免使用其他目录残留的旧副本。

## 验证与本机替换

以下为静态检查及常用定向回归，按改动增加测试。检查实际运行数量，零匹配不算通过。使用隔离的测试数据目录，禁止用真实历史做清空、迁移和同步实验。

```powershell
git diff --check
node scripts/gates/run-static-gates.mjs
cargo test --release --offline --locked -p tools3000_gpui_host -p tools3000_clipboard_ui -p tools3000_clipboard_rs -p tools3000_settings_model
& $cmake --build build --config Release --parallel 4 --target Tools3000Tests_Core Tools3000Tests_Ui
& "$bin\Tools3000Tests_Core.exe" '--gtest_filter=Drive*.*:Password*.*:ClipboardManagerTest.*:DevToolbox*.*:UpdateCheckerTest.CustomPortableReleaseOnly:UpdateCheckerTest.PortableForkRejectsUpstreamMirrorAndOriginalInstaller:CoreUpdateTest.PortableForkCooldownAndAssetVersionBinding'
& "$bin\Tools3000Tests_Ui.exe" '--gtest_filter=Clipboard*.*:SlintClipboardUiDllFfiContractTest.*'
```

1. 替换前确认进程完整路径和目标目录。正常退出目标实例及相关子进程，核实文件锁。备份将被覆盖的程序、插件和资源到仓库及运行目录外。涉及数据迁移时另备份 data，并保护备份隐私。
2. 仅按上方映射覆盖需要的文件。保留 `$run\data`、`data\config\config.json`、剪贴板、密码库、工具箱历史和本地启动脚本。禁止镜像删除、整目录清空或用空配置覆盖。对比源和目标 SHA-256。
3. 正常启动使用 `Start-Process -FilePath "$run\Tools3000.exe" -WorkingDirectory $run`。`Start-Tools3000-Dev.cmd` 带测试参数且使用本机 data，只在明确需要时用。验证托盘、快捷键、改动功能、重启持久化以及实际数据路径。异常时退出并按备份恢复程序，保留用户数据。

## Windows x64 便携包

1. 先确认 `VERSION`、Cargo 工作区版本、`src/core/update/UpdateChecker.cpp` 的 `CustomRevision` 和已有标签。自定义版示例 `v1.7.13-custom.2`，同一基础版本递增修订号，禁止复用已发布标签。文件属性可以只显示基础版本。版本修改必须在编译前完成。
2. 从同一提交构建并测试。在运行目录之外创建空的打包暂存区。按上方清单收集程序、插件 DLL 及配套 `.plugin.json`，对照 `deploy.ps1` 补齐生成的 locales、OpenCC、字体、图标、脚本、声音、壁纸及所需的 x64 VC 运行库。不要直接压缩运行目录或整个 build。排除 data、个人配置、同步文件、日志、测试程序、PDB、开发启动脚本和凭据。
3. 包根放 `portable.flag`、LICENSE、LICENSE-EXCEPTION.md、README-CUSTOM.md。说明基础版本、变动、升级与备份方式、实际签名状态及对应提交的源码链接，保留原作者署名。以下命令分阶段运行。

```powershell
$base = (Get-Content VERSION -Raw).Trim()
$revision = (Select-String 'CustomRevision = "(-custom\.\d+)"' src/core/update/UpdateChecker.cpp).Matches[0].Groups[1].Value
$tag = "v$base$revision"
$out = Join-Path $tools "distribution\$tag"
$stage = Join-Path $out 'files'
if (Test-Path $out) { throw '请先核对已有暂存区，避免混入旧产物' }
New-Item -ItemType Directory -Path $stage -Force | Out-Null
'Tools3000 Portable Edition' | Set-Content "$stage\portable.flag" -Encoding ascii
Copy-Item LICENSE,LICENSE-EXCEPTION.md -Destination $stage
# 先按清单放入程序、插件、资源、运行库及 README-CUSTOM.md，再执行下段
```

```powershell
pwsh -NoProfile -File scripts/sync-delayed-dlls.ps1 -TargetDir $stage -SearchDirs "$PWD\vcpkg_installed\x64-windows\bin;$bin"
pwsh -NoProfile -File scripts/generate-third-party-notices.ps1 -VcpkgInstalledDir "$PWD\vcpkg_installed" -Triplet x64-windows -OutputDirectory $stage -ProjectVersion $base
$zip = Join-Path $out "Tools3000-$tag-win-x64-portable.zip"
pwsh -NoProfile -File scripts/New-FastZipArchive.ps1 -SourceDirectory $stage -DestinationPath $zip
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  $(Split-Path $zip -Leaf)" | Set-Content "$out\SHA256SUMS.txt" -Encoding utf8NoBOM
Expand-Archive -LiteralPath $zip -DestinationPath "$out\smoke"
pwsh -NoProfile -File scripts/verify-packaged-smoke.ps1 -BinDirectory "$out\smoke"
```

4. 核对解压根目录直接包含 Tools3000.exe、便携标记、THIRD_PARTY_NOTICES.txt 和 SBOM.spdx.json。比对关键文件与编译输出哈希，检查无隐私数据，执行可用的安全扫描。签名或内容变化后重新打包、计算摘要并验证。不要将暂存或冒烟目录用作日常运行目录。

## 提交和发布

- 显式暂存本次文件，审阅 `git diff --cached` 并执行 `git diff --cached --check`。不使用 `git add .`。推送后核对远端分支 SHA。
- GitHub 操作参考全局 `$github-cli` 技能。发布目标为 `wy122804912/Tools3000`。检查自动工作流和标签，草稿绑定已推送的完整提交 SHA，上传便携 ZIP 与 SHA256SUMS.txt。超时先检查远端资产，避免覆盖或重复发布。
- 校验资产名、大小和摘要后再正式发布。需要应用内更新时确认 GitHub Latest 指向本版，验证匿名下载与更新器识别。不要调用上游生产发布、签名或自动安装流程。
- 交付时说明修改范围、测试结果、未验证项、本机替换状态、提交与推送状态。发布后附 Release 链接和校验值。
