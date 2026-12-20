# Jnovel

**Rust 核心引擎 + C# (.NET 9 / Avalonia 11) 跨平台桌面小说下载与电子书导出工具。**

采用净室架构融合以下三个参考项目的核心思路（参考仓库位于 `3apart/`，已被 `.gitignore` 排除，不参与构建）：

- **Tomato-Novel-Downloader**（MIT）：借鉴追加式 JSONL 断点续传缓存、稳定 `<book_id>` 目录、动态批分组与坏章二分重试隔离、EPUB 3.0 Kindle/Calibre 兼容修正（无 `ibooks.display-options.xml`）。在此致谢原作者 `zhongbai2333` 及相关贡献者。
- **so-novel**（AGPL-3.0）：**净室重写**其通用 JSON 书源规则概念（`og:*` 兜底、CSS/轻量 XPath + 链式转换、多源聚合搜索相似度排序）；已**彻底剔除**隐藏启动遥测、`System.exit(1)`、无鉴权 GET 删除、硬编码代理与 Javet/V8 重运行时（改用纯 Rust `boa_engine` 沙箱）。
- **swiftcat-downloader-flutter**（SSLA 1.0）：**净室重写**其整书缓存 ZIP 4 阶段流水线（下载 → 安全解压 → 可插拔解密 → 导出）与单框智能输入交互；**不包含**任何硬编码私有 App 签名或解密密钥，并修复了 Zip-Slip 与 XML 双转义问题。

---

## 功能特性

- **智能单框输入**：自动识别书籍网页链接、短链（白名单域名 + SSRF 校验）、纯数字 ID 与关键词，支持剪贴板粘贴替换。
- **多源聚合搜索**：并行扇出全部启用书源，按书名/作者分段权重计算相似度并过滤噪声，返回来源徽章与容错错误明细。
- **三种内置书源形态**：
  - Schema v1 JSON 通用规则引擎（CSS + 轻量 XPath + `@js` / `@base64:decode` / `@regex` / `@replace` / `@trim` 管道，`boa_engine` 纯 Rust 沙箱）。
  - 番茄小说（Tomato）适配器：网页元数据与目录解析 + 用户自定义 `api_endpoints` 内容池（轮询、探活、空载荷摘除、坏章二分隔离）。
  - 七猫缓存包骨架：默认关闭，仅当用户自行注入端点与解密密钥后启用（零硬编码密钥）。
- **可靠下载流水线**：章节批分组并发、软限流检测与冷却退避、指数退避重试、延迟二次重试（deferred retry）、坏章二分隔离、暂停/继续/取消、JSONL 追加式断点续传。
- **多格式导出**：
  - 单文件 TXT（`UTF-8` / `UTF-8 BOM` / `GB18030`）。
  - 分章目录 TXT（`0000_书籍信息.txt` + `NNNN_<章节名>.txt`）。
  - EPUB 3.0（首位无压缩 `mimetype`、`nav.xhtml` + `toc.ncx` 双导航、封面与正文内嵌图片）。
  - 离线 HTML 阅读包 ZIP（`html_zip`，含目录页、单章页、深色模式与内嵌图片）。
- **正文清洗与简繁转换**：实体有界解码、PUA/广告清理、去重复标题、段落规范化、`zhconv` 简繁转换（keep / zh-hans / zh-hant / zh-tw）。
- **本地书库与追更**：书库列表、远程新章节检测（带 10 分钟 TTL 缓存与并发扫描）、忽略更新标记、安全删除与导出历史。
- **批量搜索**：按“书名/作者”列表批量匹配最佳书源结果（`batch_search` 命令）。
- **脱敏日志与滚动文件**：自动脱敏 Cookie / Authorization / 代理密码 / Token / 解密密钥；`<data_dir>/logs/latest.log` 超过 10 MB 自动轮转。
- **零遥测**：不包含任何启动统计、匿名上报或强制联网行为。

---

## 架构概览

| 层级 | 目录 | 职责 |
|---|---|---|
| 核心引擎 | `crates/jnovel-core` | `NovelSource` Trait、HTTP 客户端池（`HttpClientPool`，`rustls` + 代理路由 + 软限流退避）、自动编码探测（UTF-8 / GBK / GB18030 / Big5）、智能输入解析、SSRF/Zip-Slip 防护、日志脱敏与滚动日志、JSON 容错提取、JSONL 断点缓存（`JournalWriter`）、AES-128-CBC 缓存包流水线、任务调度与暂停门控、追更扫描（TTL 缓存 + 并发控制） |
| 导出引擎 | `crates/jnovel-export` | 预编译 DOM 正文清洗（`CompiledCleaner`，保留合法实体、过滤 PUA 与广告、去重复标题）、`zhconv` 简繁转换、Windows 安全文件名、单/分章 TXT、EPUB 3.0（流式写入、双导航、单次 XML 转义、图片 magic bytes 嗅探与并发抓取内嵌）、离线 HTML ZIP（流式写入、内嵌图片、深色模式） |
| 书源引擎 | `crates/jnovel-sources` | Schema v1 JSON 规则引擎（`scraper` CSS + 轻量 XPath + `boa_engine` 沙箱 + 链式转换）、多源聚合搜索排序、批量搜索（`batch_search_books`）、Tomato 网页目录 + `api_endpoints` 轮询池与坏章二分隔离、七猫缓存包骨架（零硬编码密钥） |
| FFI 桥接 | `crates/jnovel-ffi` | `cdylib` 稳定 C ABI（`api_version = 1`）、全入口 `catch_unwind` panic 隔离、节流 JSON 事件回调、`csbindgen` 自动生成 C# P/Invoke |
| 桌面端 | `desktop/` | `.NET 9` + **Avalonia UI 11.3 + FluentAvaloniaUI 2.4.1** + `CommunityToolkit.Mvvm`，含聚合搜索、书籍详情、下载任务、本地书库、书源规则、设置诊断 6 大视图；`PlatformShell` 支持 Windows / macOS / Linux 打开目录与定位文件 |

```text
JNOVEL/
├── Cargo.toml                     # Rust Workspace（edition 2024）
├── ARCHITECTURE.md                # 架构设计与路线图详情
├── config/
│   ├── config.default.toml        # 默认配置模板
│   └── rules/rule-template.json   # 通用书源规则模板（Schema v1）
├── crates/
│   ├── jnovel-core/               # 模型/Trait、HTTP 池、编码、输入解析、安全、缓存、调度、追更、日志
│   ├── jnovel-sources/            # RuleEngine、聚合/批量搜索、Tomato、七猫骨架、JS 沙箱
│   ├── jnovel-export/             # 清洗、简繁转换、文件名安全、TXT / EPUB3 / HTML ZIP、图片处理
│   └── jnovel-ffi/                # C ABI、JSON 命令层、事件回调、csbindgen 绑定
├── desktop/
│   ├── Jnovel.sln
│   ├── Directory.Build.props      # 统一 net9.0、ImplicitUsings、Nullable
│   ├── Directory.Packages.props   # 中心化 NuGet 版本管理
│   └── src/
│       ├── Jnovel.Contracts/      # DTO、事件、IJnovelEngine
│       ├── Jnovel.Interop/        # SafeHandle、P/Invoke（自动生成）、JSON 封装、事件 Channel
│       ├── Jnovel.App/            # Avalonia 桌面主应用（MainWindow / ViewModel / PlatformShell）
│       └── Jnovel.Tests/          # xUnit 集成测试
├── scripts/
│   ├── build-dev.ps1              # 构建 Rust + .NET 并运行全部测试
│   ├── ci-check.ps1               # 本地复现 CI 检查
│   └── publish-win-x64.ps1        # 发布自包含 win-x64 包
└── 3apart/                        # 三份参考仓库（只读，不参与构建）
```

完整架构说明见 [ARCHITECTURE.md](ARCHITECTURE.md)。

---

## 前置环境与一键构建

已验证环境：`rustc 1.97.1` / `cargo 1.97.1` / `.NET SDK 9.0.314`（Windows x64）。

```powershell
# 一键构建 Rust + .NET 并运行全部测试
./scripts/build-dev.ps1

# 启动桌面应用
dotnet run --project desktop/src/Jnovel.App

# 发布自包含 Windows x64 包到 dist/win-x64
./scripts/publish-win-x64.ps1

# 本地复现 CI 全套检查（rustfmt / clippy / cargo test / dotnet format / dotnet test / NuGet 漏洞扫描）
./scripts/ci-check.ps1
```

单独运行测试：

```powershell
cargo test --workspace
dotnet test desktop/Jnovel.sln
```

## CI/CD 自动化（GitHub Actions）

所有第三方 Action 均已锁定至完整 Commit SHA，默认最小权限（`contents: read`），所有动态变量经由 `env:` 传入以防脚本注入：

- [ci.yml](.github/workflows/ci.yml)：`push`/`pull_request` 到 `main` 时执行 `rustfmt`、`clippy -D warnings`、`dotnet format --verify-no-changes`，并在 `windows-2022` / `ubuntu-24.04` / `macos-14` 三平台矩阵运行 Rust 与 .NET 集成测试（Linux 端同步校验 `csbindgen` 生成的 `NativeMethods.g.cs` 是否漂移）。
- [release.yml](.github/workflows/release.yml)：推送 `vX.Y.Z` 标签（或手动 `workflow_dispatch`）时自动打包 `win-x64`（`.zip`）、`linux-x64`（`.tar.gz`）、`osx-arm64`（`.tar.gz`）与 `SHA256SUMS.txt` 并发布 GitHub Release。
- [security.yml](.github/workflows/security.yml)：`cargo audit`、NuGet 传递依赖漏洞扫描与仓库卫生检查（禁止提交 `3apart/` 及参考仓库遥测/私有密钥字面量）。
- [setup-toolchain](.github/actions/setup-toolchain/action.yml)：跨工作流复用的 Rust + .NET 9 + 缓存 Composite Action。
- [dependabot.yml](.github/dependabot.yml)：每周自动分组检查 Cargo、NuGet 与 GitHub Actions 更新。

## 桌面端视图

| 视图 | 能力 |
|---|---|
| 聚合搜索 | 单框智能输入、多源流式结果、相似度与来源展示、一键进入详情 |
| 书籍详情 | 元数据卡片、目录预览、下载范围与导出格式选择（`epub` / `txt` / `chapter_txt` / `html_zip`）、简繁与 TXT 编码 |
| 下载任务 | 任务队列、进度/速度展示、暂停/继续/取消、打开输出文件或所在目录 |
| 本地书库 | 已缓存/已导出书籍、追更检测、忽略更新、删除与导出历史 |
| 书源规则 | 书源启停、延迟测速、规则 JSON 校验与保存热加载、Tomato `api_endpoints` 与七猫骨架参数 |
| 设置诊断 | 主题、下载目录、并发与限速、默认导出选项、脱敏实时日志 |

## 配置与书源说明

默认配置模板见 [config/config.default.toml](config/config.default.toml)，主要字段：

- `data_dir` / `download_dir` / `log_level`
- `[network]`：`timeout_ms`、`max_retries`、`min_interval_ms` / `max_interval_ms`、`proxy_url`、`allow_private_network`
- `[scheduler]`：`max_concurrent_tasks`、`progress_throttle_ms`
- `[export]`：`default_format`（`txt` / `chapter_txt` / `epub` / `html_zip`）、`txt_encoding`、`chinese_conversion`、`first_line_indent_em`、`embed_images`、`archive_existing`
- `[sources.tomato]`：`enabled`、`api_endpoints`、`directory_interval_ms`
- `[sources.qimao]`：`enabled`（默认 `false`）、`api_base_url`、`chapter_api_base_url`、`decrypt_key_hex`

书源配置要点：

1. **通用 JSON 规则（Schema v1）**：参考 [config/rules/rule-template.json](config/rules/rule-template.json)，可在应用“书源规则”视图校验、保存并热加载。所有时间字段统一为**毫秒（`*_ms`）**。
2. **番茄小说（Tomato）**：网页元数据与目录直接解析；正文抓取请在“书源规则”视图填写第三方 `api_endpoints` 地址（每行一个）。
3. **七猫缓存包骨架**：默认关闭且不含任何私有签名盐或硬编码 AES 密钥；仅当用户自行填写 `api_base_url`、`chapter_api_base_url` 与 32 位十六进制 `decrypt_key_hex` 后才会启用。

## FFI JSON 命令一览

`jnovel_invoke_json` 通过请求中的 `cmd` 字段分发（`api_version = 1`）：

- 基础：`ping`、`parse_input`、`resolve_short_link`、`formats_list`、`logs_recent`
- 搜索：`search`（单源/聚合）、`batch_search`
- 书籍：`book_detail`、`book_toc`
- 任务：`task_submit`、`task_pause`、`task_resume`、`task_cancel`、`task_list`、`smoke_task`
- 书库：`library_list`、`library_check_updates`、`library_set_ignore_updates`、`library_delete`、`history_list`
- 书源：`sources_list`、`sources_test_latency`、`sources_import_validate`、`sources_save_rule`、`sources_set_enabled`
- 配置：`config_get`、`config_set`

## 性能设计

- **连接复用**：`HttpClientPool` 复用底层 HTTP 客户端，减少重复 TLS 握手开销。
- **流式导出**：EPUB 3.0 与 HTML ZIP 采用缓冲流式写入（`.part` 临时文件 + 原子重命名），避免整书驻留内存。
- **预编译清洗**：`CompiledCleaner` 预先编译正则与选择器，配合 `Cow` 零拷贝快路径。
- **缓冲日志**：`JournalWriter` 批量写入章节日志，降低频繁小写入开销。
- **并发图片抓取**：导出阶段并发下载正文图片并内嵌，正文插图按 SHA-1 去重缓存。
- **追更限流**：`scan_updates_cached` 使用 10 分钟 TTL 缓存与 4 路并发扫描，重复刷新不重复请求远端。

## 安全与隐私承诺

- **零遥测**：不包含任何启动统计、匿名上报或强制联网行为。
- **SSRF 防护**：默认拒绝回环、私网、链路本地地址（仅在手动开启调试选项时放行）。
- **Zip-Slip & Zip Bomb 防护**：规范化路径前缀校验、拒绝符号链接、限制条目数与解压总大小。
- **JS 沙箱**：`boa_engine` 纯 Rust 上下文，设置循环步数与栈上限，无文件/网络/进程访问权限。
- **脱敏日志**：自动脱敏 `Cookie`、`Authorization`、代理密码、Token 与解密密钥；滚动日志同样经过脱敏。

## 测试

- **Rust**：各 crate 单元测试 + `crates/jnovel-sources/tests/integration_mock.rs` 本地 Mock HTTP 端到端集成测试（规则引擎、Tomato 分组/二分重试、加密 ZIP 流水线、导出格式、编码探测、智能输入与安全防护等）。
- **C#**：`desktop/src/Jnovel.Tests/NativeEngineTests.cs` 通过 FFI 验证 ping、书源/格式/配置读写、规则校验、日志、书库、任务暂停/继续/取消等链路。
- **CI 三平台矩阵**：Windows / Linux / macOS 构建与测试，并在 Linux 端校验绑定生成文件无漂移。

## 许可证

本项目采用 **Apache License 2.0** 协议，详见 [LICENSE](LICENSE)。
