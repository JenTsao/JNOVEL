# Jnovel 架构设计与开发路线图

> **定位**：基于 **Rust 核心引擎 + C# (.NET 9) 桌面客户端** 的跨平台（优先 Windows x64）净室小说下载与电子书导出工具。  
> **参考来源**（位于 [3apart](file:///J:/PROJECT/RUST%20Project/JNOVEL/3apart)，仅作只读参考，不参与构建）：
> [Tomato-Novel-Downloader](file:///J:/PROJECT/RUST%20Project/JNOVEL/3apart/Tomato-Novel-Downloader)（MIT）、
> [so-novel](file:///J:/PROJECT/RUST%20Project/JNOVEL/3apart/so-novel)（AGPL-3.0）、
> [swiftcat-downloader-flutter](file:///J:/PROJECT/RUST%20Project/JNOVEL/3apart/swiftcat-downloader-flutter)（SSLA 1.0）。

---

## 1. 目标、原则与合规边界

### 1.1 一期目标（已确认范围）
- **交互形态**：C# (.NET 9) 桌面级应用，核心引擎全部由 Rust 实现。
- **书源能力**：
  1. 通用 JSON 规则引擎（CSS / 轻量 XPath、`og:*` 兜底、JS/Base64/Regex 管道、多源聚合搜索与相似度排序）。
  2. 番茄 / Tomato 适配器（网页元数据与目录解析 + 可配置 `api_endpoints` 第三方内容池）。
  3. 整书缓存 ZIP 流水线 + 七猫适配器骨架（通过配置注入端点与参数，**不硬编码私有密钥/签名**）。
- **导出与辅助能力**：
  - 单文件 TXT 与分章目录 TXT（可选编码）。
  - EPUB 3.0（封面、双导航目录、CSS、Kindle/Calibre 兼容修正、正文图片内嵌）。
  - 简繁转换（`zhconv`）与单框智能输入解析（ID / 网页链接 / 短链 / 关键词）。
- **二期预留**：PDF（A5 中文避头尾折行）、离线 HTML ZIP、Edge TTS 有声书、轻量 CLI / 本地 Web UI。

### 1.2 许可证与净室策略
| 参考仓库 | 原协议 | 复用策略 | 必须剔除的问题 |
|---|---|---|---|
| `Tomato-Novel-Downloader` | **MIT** | 可借鉴架构与算法模式，并在致谢中保留 MIT 版权声明 | 闭源外部 crate 硬依赖、Web 下载白名单漏 `.pdf`、未接线的死配置字段、纯正则 HTML 解析 |
| `so-novel` | **AGPL-3.0** | **仅净室重写**（借鉴规则引擎概念、聚合排序思路与反爬规律，不复制源码/资源/规则正文） | 隐藏启动遥测 `ClientReportRepository`、错误时 `System.exit(1)`、`GET /book-delete`、硬编码 `127.0.0.1:8000` CF 代理、全量剥离 HTML 实体、`Javet/V8` 重运行时、`SearchParser` 默认 UTF-8 乱码 |
| `swiftcat-downloader-flutter` | **SSLA 1.0**（非商业强传染） | **仅净室重写**（借鉴“整书缓存 ZIP → 解压 → 解密 → 导出”流水线与智能输入交互） | 硬编码私有 App 签名/AES 密钥、EPUB 双重 XML 转义、悬空字体引用、Zip-Slip 未校验路径、重复 `BookDownloader` 类 |

> **建议协议**：`Jnovel` 自身采用 **MIT** 或 **Apache-2.0**（待确认），仓库根目录与 `3apart/` 严格隔离，确保零 AGPL/SSLA 代码污染。

### 1.3 已验证的本机工具链
- **Rust**：`rustc 1.97.1` / `cargo 1.97.1`
- **.NET**：`.NET SDK 9.0.314`（`win-x64`，已装 `Microsoft.WindowsDesktop.App 9.0.16`，无 MAUI/移动端 Workload）
- **Node/pnpm**：`node v24.18.0` / `pnpm 10.34.5`（核心与桌面端不强依赖 Node）

---

## 2. 总体架构

```mermaid
flowchart TB
    subgraph Desktop["desktop/ — C# (.NET 9) 桌面客户端"]
        UI["Jnovel.App (推荐 Avalonia 11 / 备选 WPF)<br/>搜索 · 详情 · 任务队列 · 书库 · 规则 · 设置"]
        VM["ViewModels (CommunityToolkit.Mvvm)<br/>Channel 事件合帧 · UI 线程解耦"]
        Interop["Jnovel.Interop<br/>SafeHandle · P/Invoke (csbindgen) · JSON 信封"]
        Contracts["Jnovel.Contracts<br/>IJnovelEngine · DTO · Event 模型"]
    end

    subgraph Rust["crates/ — Rust 核心引擎 (Cargo Workspace)"]
        FFI["jnovel-ffi (cdylib)<br/>C ABI · catch_unwind · 回调事件节流"]
        Core["jnovel-core<br/>NovelSource Trait · HTTP/编码探测/代理<br/>智能输入解析 · JSONL 断点缓存 · 任务调度"]
        Sources["jnovel-sources<br/>RuleEngine (boa_engine 沙箱)<br/>TomatoAdapter · BulkArchive / QimaoSkeleton"]
        Export["jnovel-export<br/>DOM 清洗 · 简繁转换 (zhconv)<br/>TXT (单/分章) · EPUB 3.0 · 图片缓存"]
    end

    UI --> VM --> Contracts
    Contracts --> Interop
    Interop <-->|"C ABI + JSON 信封 / 节流回调"| FFI
    FFI --> Core
    Core --> Sources
    Core --> Export
    Sources --> Export
```

### 2.1 关键技术选型对比与推荐

#### (1) C# 桌面 UI 框架
| 方案 | 优点 | 局限 | 结论 |
|---|---|---|---|
| **Avalonia UI 11 + FluentAvaloniaUI** | 纯 NuGet 安装、无需额外 Workload；跨 Windows/macOS/Linux 与 Rust 引擎匹配；现代 Fluent 外观与虚拟化成熟 | 部分 Win32 特性需少量适配 | **推荐** |
| **WPF (`net9.0-windows`) + WPF-UI** | 本机已装 `WindowsDesktop.App 9.0.16`，Windows 原生渲染轻量稳定 | 仅限 Windows | 备选（拍板即可切换，ViewModel 与 Interop 不受影响） |

#### (2) Rust ↔ C# 桥接方式
| 方案 | 优点 | 局限 | 结论 |
|---|---|---|---|
| **`jnovel-ffi`（`cdylib` + `csbindgen` + C ABI + JSON 信封）** | 零端口冲突、零僵尸子进程、零防火墙弹窗、启动瞬时；`csbindgen` 自动生成 C# P/Invoke 避免签名漂移 | 需严守 panic 隔离与内存释放契约 | **推荐** |
| 本地 Named Pipe / HTTP+SSE Sidecar | 进程崩溃隔离、方便未来外部脚本复用 | 增加进程生命周期管理、启动延迟与序列化成本 | 备选（通过 `IJnovelEngine` 抽象保留扩展空间） |

#### (3) JSON 规则 JS 沙箱引擎
| 方案 | 优点 | 局限 | 结论 |
|---|---|---|---|
| **`boa_engine`（纯 Rust）** | Windows MSVC 零 C/bindgen 编译风险、静态链接友好、内置沙箱可控 | 极端复杂脚本性能弱于 QuickJS | **推荐（一期默认）** |
| **`rquickjs`（QuickJS C 绑定）** | 体积小、执行快、ES2023 兼容好 | Windows 构建需 C 工具链与 bindgen | 可作为二期 Cargo feature 选项 |

---

## 3. 目录结构规划

```text
JNOVEL/
├── Cargo.toml                     # Rust Workspace 根配置
├── Cargo.lock
├── ARCHITECTURE.md                # 本文件
├── config/
│   ├── config.default.toml        # 默认配置模板
│   └── rules/
│       └── rule-template.json     # 通用书源规则模板（含字段说明，无站点私有密钥）
├── crates/
│   ├── jnovel-core/               # 数据模型、Trait、HTTP、智能解析、断点缓存、调度、安全与日志
│   ├── jnovel-sources/            # RuleEngine、TomatoAdapter、BulkArchivePipeline、QimaoSkeleton
│   ├── jnovel-export/             # 正文清洗、简繁转换、文件名安全、TXT、EPUB 3.0、图片缓存
│   ├── jnovel-ffi/                # C ABI cdylib、panic 防护、事件回调、csbindgen 构建脚本
│   └── jnovel-cli/                # （可选）轻量开发调试 CLI，用于无 GUI 快速联调
├── desktop/
│   ├── Jnovel.sln
│   ├── Directory.Build.props      # 统一 net9.0、Nullable、WarningsAsErrors
│   ├── Directory.Packages.props   # 中心化 NuGet 版本管理
│   └── src/
│       ├── Jnovel.Contracts/      # DTO、事件、错误码、IJnovelEngine
│       ├── Jnovel.Interop/        # SafeHandle、csbindgen P/Invoke、JSON 封装、事件 Channel
│       ├── Jnovel.App/            # Avalonia 11（或 WPF）桌面主应用
│       └── Jnovel.Tests/          # xUnit 测试（Interop/DTO/ViewModel）
├── scripts/
│   ├── build-dev.ps1              # 构建 jnovel_ffi.dll 并同步到桌面端输出目录
│   └── publish-win-x64.ps1        # 发布自包含 win-x64 桌面包
└── 3apart/                        # 三份参考仓库（只读，不参与构建）
```

---

## 4. 核心模块详细设计

### 4.1 `jnovel-core`：统一引擎骨架

#### 4.1.1 统一 `NovelSource` Trait 与双拉取模式
将三个仓库截然不同的抓取方式收敛到统一能力抽象：

```rust
pub struct SourceCapabilities {
    pub search: bool,
    pub book_detail: bool,
    pub per_chapter: bool,   // Tomato / 通用规则站
    pub bulk_archive: bool,  // 整书缓存 ZIP 流水线（借鉴 swiftcat）
    pub covers: bool,
    pub needs_proxy: bool,
    pub supports_resume: bool,
}

#[async_trait]
pub trait NovelSource: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn capabilities(&self) -> SourceCapabilities;
    fn matches_url(&self, url: &str) -> bool;

    async fn search(&self, query: &str, opts: &SearchOptions, ctx: &RequestCtx)
        -> Result<Vec<SearchHit>, SourceError>;
    async fn fetch_book_detail(&self, book_ref: &BookRef, ctx: &RequestCtx)
        -> Result<BookDetail, SourceError>;
    async fn fetch_toc(&self, book_ref: &BookRef, ctx: &RequestCtx)
        -> Result<Vec<ChapterRef>, SourceError>;

    // 模式 A：逐章/分批抓取（默认返回 Unsupported）
    async fn fetch_chapters_batch(&self, req: &BatchChapterReq, ctx: &RequestCtx)
        -> Result<Vec<ChapterPayload>, SourceError>;

    // 模式 B：整书缓存包下载（默认返回 Unsupported）
    async fn fetch_archive_stream(&self, book_ref: &BookRef, ctx: &RequestCtx)
        -> Result<ArchiveFetchResult, SourceError>;
}
```

#### 4.1.2 下载流水线与进度模型
- **`PerChapterPipeline`**（服务 Tomato 与通用规则站）：
  - 支持动态批分组（Tomato 第三方接口 15–25 章/批；通用规则站 1 章/次）。
  - 单源 `Semaphore` 并发控制 + `[min_interval_ms, max_interval_ms]` 随机抖动限速。
  - 指数退避 + 抖动重试；批量失败时延迟进入**二分拆分重试**（`N → N/2 → ... → 1`），隔离单个坏章不拖垮整批。
  - 章内多页抓取内置 `HashSet<Url>` 环路检测 + `max_chapter_pages`（默认 30）上限。
  - 支持下载范围（全本 / `[start, end]` / 最新 `N` 章）与 4 种模式：`Resume`、`Full`、`FailedOnly`、`RangeIgnoreHistory`。
- **`BulkArchivePipeline`**（借鉴 `swiftcat`）：
  - 4 阶段加权进度：`0–40%` 下载整包 → `40–50%` 安全解压 → `50–70%` 可插拔解密 → `70–100%` 对齐目录并导出。
  - 解压强制校验 **Zip-Slip**（规范化路径前缀校验、拒绝绝对路径/`..`/符号链接）与 **Zip Bomb**（最大条目数、单文件/总解压字节上限）。
  - 解密通过 `PayloadDecryptor` Trait 抽象，内置空实现（透传）和标准 AES-128-CBC 适配器（**密钥必须由用户配置注入，零硬编码密钥**）。

#### 4.1.3 智能输入解析（`SmartInputParser`）
单个输入框按优先级解析为结构化枚举 `ParsedInput`：
1. `BookUrl { source_id, book_id, normalized_url }`：匹配 Tomato 网页/短链、七猫链接/分享链接（仅当适配器已配置）、或任意已启用规则的 `url` 前缀。
2. `ShortLink { url }`：仅对**白名单域名**发起 `HEAD`/`GET` 解析跳转，校验目标 Host 与非私网 IP（防 SSRF）。
3. `NumericId { id }`：返回候选来源列表（用户默认源优先，或弹窗选择）。
4. `Keyword { text }`：进入单源或聚合搜索。
5. 剪贴板粘贴支持（在 C# 端读取剪贴板并保留光标/选区替换，自动提取链接中的 BookID）。

#### 4.1.4 HTTP 层、编码探测与代理
- 基于 `reqwest 0.12`（`rustls-tls`、`cookies`、`gzip`/`brotli`/`deflate`、`socks`）。
- **字符集自动探测**：优先级 `规则显式指定` > `HTTP Content-Type charset` > `HTML <meta charset>` 嗅探 > `chardetng` 字节采样 > `UTF-8`，彻底修复 `so-novel` 在 GBK/GB18030/Big5 搜索页乱码问题。
- **代理路由**：支持全局代理与**按源覆写**（HTTP/HTTPS/SOCKS5 + 账密）；`ignore_ssl` 按源独立生效且默认 `false`。
- **错误与软限流识别**：校验 HTTP 状态码，同时支持规则级 `rate_limit_markers` 检测“200 OK 但正文提示访问频繁”的软限流，自动进入冷却退避。

#### 4.1.5 缓存、断点续传、配置与日志
- **稳定缓存路径**：`<data_dir>/cache/<source_id>/<book_id>/` + `.jnovel-cache` 归属标记；书名修改不复制/不丢失缓存。
- **崩溃安全日志式缓存**（借鉴 `Tomato`）：
  - `meta.json`：书籍元信息、目录快照、历史书名、`ignore_updates` 标记。
  - `chapters.jsonl`：追加式章节内容日志（每完成一章追加一条记录，崩溃最多丢失当前在途章）。
  - 定期或完成导出后按配置压缩清理。
- **任务调度器（`TaskManager`）**：支持任务队列、最大并行任务数（默认 2，可调）、独立 `CancellationToken`、暂停/继续门控。
- **配置与权限**：TOML/JSON 配置文件（临时文件 + 原子重命名），支持损坏恢复与备份；Windows 下校验非重解析点并限制当前用户 ACL。
- **日志与脱敏**：`tracing` + 滚动文件日志 + 内存中向 C# 推送日志；内置脱敏过滤器（Cookie、`Authorization`、代理账密、`decrypt_key`、可选隐藏第三方 `api_endpoints` 域名）。
- **零遥测**：不发送任何启动统计或匿名上报。

---

### 4.2 `jnovel-sources`：书源实现

#### 4.2.1 通用规则引擎（`RuleEngine`）
- **改进版 JSON 规则 Schema v1**（消除 `so-novel` 模板与代码的漂移）：
  - 显式稳定 `id`（string，避免增删规则导致 ID 变更）、`name`、`url`（匹配前缀）、`language`（BCP-47，加载时统一 `replace('_', '-')`）、`encoding`、`need_proxy`、`ignore_ssl`、`enabled`。
  - `search`：`disabled`、`url`、`method`（`get`/`post`）、`data`、`cookies`（兼容字符串与键值对象）、`headers`、`result`、`book_name`/`author`/`category`/`latest_chapter`/`last_update_time`/`status`/`word_count`/`next_page`。
  - `book`：默认自动兜底 `og:novel:*`、`og:image`、`<meta name="description">`。
  - `toc`：`url`、`list`、`item`、`is_desc`、`next_page`（支持 `<select><option>` 一次展开或翻页，带环路检测）。
  - `chapter`：`title`、`content`、`paragraph_tag_closed`、`paragraph_tag`、`filter_text`（正则）、`filter_tags`（CSS）、`next_page`、`next_page_in_js`、`next_chapter_link`、`rate_limit_markers`。
  - `crawl`：单位统一明确为毫秒（`min_interval_ms`、`max_interval_ms`、`retry_min_interval_ms`、`retry_max_interval_ms`、`concurrency`、`max_attempts`、`timeout_ms`）。
- **多文件/多目录加载**：支持同时激活多个规则文件与用户自定义目录，单独启停与测速（`HEAD` / 轻量探针）。
- **提取器与链式管道**：
  - 选择器：`scraper`（CSS）+ 属性修饰符（`@href`/`@src`/`@text`/`@html`/`@attr(k)`）+ 一期常用 XPath 子集（如 `//div[@id='x']/a/@href`）或透明降级提示。
  - 后处理链：`@js:<code>`（`boa_engine` 沙箱，限制执行时间/循环步数，禁止 IO/网络/环境访问）、`@base64:decode`、`@regex:<pat>:<rep>`、`@replace:<a>:<b>`、`@trim`。
- **多源聚合搜索**：
  - 并行扇出到全部启用搜索源（全局并发上限 + 单源超时）；单源达到 `search_limit` 即停止翻页。
  - 按查询词长度与书名/作者分段权重计算相似度，过滤低分噪声，保留来源徽章，支持按“书名+作者”聚合或平铺展示。
- **规则校验器**：在导入/编辑规则时输出精确字段错误与测试抓取预览。

#### 4.2.2 番茄 / Tomato 适配器（`TomatoSource`）
- **元数据与目录**：网页 HTML 解析（`__NEXT_DATA__` / `__INITIAL_STATE__` / `ld+json` / `scraper` 选择器 fallback），目录请求带 800ms 节流、403 Cookie 预热与指数退避。
- **正文获取**：对接用户配置的 `api_endpoints` 第三方内容池，提供：
  - 启动单章探活 + 轮询负载均衡 + 空载荷自动摘除。
  - 动态 15–25 章分组并发抓取 + 延迟二分重试隔离坏章。
- **可扩展接口**：预留 `TomatoContentProvider` Trait，未来若有合法自定义后端可直接挂载，不强绑任何闭源库。

#### 4.2.3 整书缓存 ZIP 适配器与七猫骨架（`ArchiveCacheSource` / `QimaoSkeleton`）
- 实现完整的 `BulkArchivePipeline`：流式拉取 ZIP → 安全解压 → 按文件名匹配章节 ID → 调用可插拔 `PayloadDecryptor` → 按目录排序重组。
- `QimaoSkeleton` 暴露配置模型：
  - `enabled`（默认 `false`）
  - `api_base_url` / `chapter_api_base_url`
  - `signing_config`（可选，由用户外部提供，仓库内无私有签名盐）
  - `decrypt_config`（可选，如算法名 + `key_hex`，仓库内无硬编码密钥）
- 未配置必需项时返回结构化错误 `SourceNotConfigured`，并在 UI 清晰提示配置入口；自动化测试使用本地 Mock HTTP Server + 自造加密测试 ZIP 完成端到端验证。

---

### 4.3 `jnovel-export`：清洗、简繁转换与导出

#### 4.3.1 正文清洗管道（`ContentCleaner`）
严格按以下顺序处理（避免破坏合法字符或 XHTML）：
1. **有界实体解码**（最多 4 轮），仅剔除不可见控制符、零宽符与私用区字符（PUA），**保留合法 HTML 转义语义**。
2. **DOM 节点过滤**：用 `scraper` 移除 `<script>`/`<style>` 及规则 `filter_tags`。
3. **文本过滤**：按规则 `filter_text` 正则清理广告句与网站提示。
4. **标题与段落规范化**：去除正文首行与章节标题重复文本；可选 `1.标题 → 第1章 标题`；闭合段落或按 `paragraph_tag`（如 `<br>+`）切分为规范 `<p>`。
5. **简繁转换（`zhconv`）**：按目标配置（`Keep` / `ZhHans` / `ZhHant` / `ZhTW`）转换书名、作者、简介、卷名、章节标题与正文。

#### 4.3.2 安全文件名与原子落盘
- `safe_fs_name`：替换 Windows 禁用字符 `[\/:*?"<>|]`、去除尾随点与空格、规避保留设备名（`CON`/`PRN`/`AUX`/`NUL`/`COM1-9`/`LPT1-9`）、控制最大字节/字符长度。
- 导出先写入 `<target>.part`，完成后校验大小并原子重命名；同名旧文件按配置归档到 `olds/` 或提示覆盖。

#### 4.3.3 TXT 导出
- **单文件合集**：书名/作者/来源/简介头信息、卷标题、段落首行全角双空格（`\u3000\u3000`），支持 `UTF-8` / `UTF-8 BOM` / `GB18030`。
- **分章目录**：`<书名>/0000_书籍信息.txt` + `NNNN_<章节名>.txt`。

#### 4.3.4 EPUB 3.0 导出
采用 `zip` + `quick-xml`（或 `epub-builder` + 后处理）精确掌控容器结构：
- `mimetype` 必须是 ZIP 第 1 个条目且为 `CompressionMethod::Stored`。
- 确定性 `UUID v5`（基于 `source_id + book_id`）写入 `content.opf`，同时生成 EPUB3 `nav.xhtml` 与兼容 `toc.ncx`（同步 `dtb:uid`）。
- 不生成 `com.apple.ibooks.display-options.xml`（改善 Kindle / Calibre 字体回退）。
- 所有文本通过 `quick-xml` 单次转义，彻底杜绝双重转义；不写入不存在的 `@font-face` 声明。
- 内置清爽默认 CSS（支持自定义 `first_line_indent_em` 与行距）。
- 封面与正文插图：按 SHA-1 去重缓存、magic bytes 探测真实图片类型（PNG/JPEG/WebP/GIF）、跳过不支持的 HEIC/HEIF 防止异常、可选 `image` 缩放与转码。

---

### 4.4 `jnovel-ffi`：Rust ↔ C# 稳定 C ABI

```mermaid
sequenceDiagram
    participant CSharp as C# (Jnovel.Interop)
    participant FFI as jnovel-ffi (cdylib)
    participant Core as Tokio TaskManager

    CSharp->>FFI: jnovel_engine_create(config_json, cb, user_data)
    FFI-->>CSharp: EngineHandle* (由 C# SafeHandle 托管)
    CSharp->>FFI: jnovel_invoke_json(handle, req_json)
    FFI->>Core: spawn 异步任务，立即返回 task_id
    FFI-->>CSharp: resp_json ("{ok:true, data:{task_id:...}}")
    loop 节流推送 (≥100ms 或进度变化 ≥1%)
        Core->>FFI: ProgressEvent / LogEvent
        FFI->>CSharp: cb(event_json, user_data)
        Note over CSharp: 仅写入 Channel<EngineEvent><br/>不在回调线程触碰 UI 或重入 FFI
    end
    CSharp->>FFI: jnovel_string_free(resp_json)
    CSharp->>FFI: jnovel_engine_destroy(handle)
```

#### 导出函数清单（`api_version: 1`）
| 函数签名（概念） | 职责 |
|---|---|
| `jnovel_api_version() -> u32` | 启动时校验 DLL 与 C# 契约版本一致 |
| `jnovel_engine_create(config_json, event_cb, user_data) -> *mut JnovelEngine` | 初始化配置、日志、Tokio Runtime 与书源注册表 |
| `jnovel_invoke_json(engine, req_json) -> *mut c_char` | 统一命令入口（同步轻查询或提交异步任务返回 `task_id`） |
| `jnovel_cancel_task(engine, task_id_utf8) -> i32` | 取消指定任务（无阻塞） |
| `jnovel_string_free(ptr)` | 释放由 Rust 分配的 UTF-8 C 字符串 |
| `jnovel_engine_destroy(engine)` | 优雅取消在途任务、flush 日志并释放引擎 |

#### 关键安全约束
1. 每个 `extern "C"` 入口必须使用 `std::panic::catch_unwind` 包裹，panic 转为结构化错误 JSON，**禁止跨 FFI 展开**。
2. 回调内 C# **不得**直接更新 UI 或同步重入 `jnovel_invoke_json`；只做 UTF-8 解码 + 投递 `Channel`。
3. 导出命令集（JSON `cmd` 字段）：`ping`、`parse_input`、`search`（单源/聚合）、`book_detail`、`book_toc`、`task_submit`、`task_pause`、`task_resume`、`task_cancel`、`task_list`、`library_list`、`library_check_updates`、`library_delete`（移入回收站或确认删除）、`sources_list`、`sources_test_latency`、`sources_import_validate`、`sources_save_rule`、`config_get`、`config_set`、`history_list`。
4. 由 `csbindgen` 在构建期生成 C# P/Invoke 声明，消除手工对齐误差。

---

### 4.5 `desktop/`：C# (.NET 9) 桌面客户端页面规划

| 页面 / 区域 | 核心功能 |
|---|---|
| **全局智能搜索栏** | 识别 BookID / 网页链接 / 短链 / 关键词；粘贴按钮（保留光标与选区替换）；一键清空 |
| **聚合搜索页** | 多源实时流式返回结果、相似度与字数/状态/来源筛选、封面缩略图、来源可用性徽章 |
| **书籍详情与下载面板** | 元数据卡片、虚拟化目录预览、范围选择（全本/区间/最新 N 章）、导出格式（单 TXT / 分章 TXT / EPUB 3.0）、简繁选项、输出目录选择 |
| **下载任务中心** | 多任务队列、逐章进度或 4 阶段缓存包加权进度条、速度/耗时、暂停/继续/取消、失败章一键重试、完成 toast 与打开文件/目录 |
| **本地书库与更新** | 已缓存/导出书籍列表、远程新章节检测、一键增量追更、旧版本归档浏览、安全删除确认（默认回收站） |
| **书源与规则管理** | 规则文件与单源启停、延迟测速、规则导入与校验编辑器、Tomato `api_endpoints` 配置、七猫骨架参数配置（默认折叠并明示需自行填写）、按源代理 |
| **设置与诊断** | 主题跟随系统/浅/深、默认下载目录、并发与限速、简繁默认、TXT 默认编码、脱敏实时日志与导出诊断包 |

**性能设计**：
- C# 通过 `ChannelReader<EngineEvent>` 在后台循环读取并按 50–100ms 合帧，通过 `Dispatcher.UIThread.Post` 批量更新 `ObservableCollection` / 进度属性，避免 5000 章高速下载卡死 UI。
- 搜索结果、目录、书库列表、日志列表全部使用虚拟化容器。

---

## 5. 安全、健壮性与测试策略

### 5.1 安全红线
- **SSRF 防护**：短链解析、图片拉取与规则请求仅允许 `http`/`https`；默认拒绝回环/私网/链路本地 IP（`127.0.0.0/8`、`10.0.0.0/8`、`172.16.0.0/12`、`192.168.0.0/16`、`169.254.0.0/16`、`::1`），仅在用户显式配置代理或本地测试模式时放行。
- **Zip-Slip & Zip Bomb 防护**：解压与打包均校验规范化路径边界与条目数/体积上限。
- **JS 沙箱**：`boa_engine` 禁用文件/网络/进程/环境变量访问，限制循环迭代与超时。
- **隐私脱敏**：配置文件与日志中自动脱敏 Cookie、Token、代理密码及解密密钥；桌面端支持将敏感参数迁移至 Windows DPAPI（二期加强）。
- **零遥测**：无任何隐藏上报、强制联网检查或未经用户授权的外部请求。

### 5.2 测试策略
- **Rust 单元测试**：`SmartInputParser`、编码探测（UTF-8 / GBK / GB18030 / Big5）、`ContentCleaner`（实体保留 / PUA / 重复标题）、`safe_fs_name`（Windows 保留名）、`zhconv`、Zip-Slip 拦截、JSONL 崩溃恢复、EPUB 结构合规校验（`mimetype` 首位无压缩、单次 XML 转义、无悬空引用）。
- **Rust 集成测试**（使用本地 Mock HTTP Server，不依赖外网）：
  - 通用规则站（搜索分页 + `og:*` 兜底 + JS/Base64 管道 + 章内分页环路保护 + 软限流退避）。
  - Tomato 适配器（批量分组 + 坏章二分重试隔离 + `api_endpoints` 空载荷摘除）。
  - 整书缓存 ZIP 流水线（自造加密测试 ZIP → 解压 → 解密 → 导出 TXT/EPUB3）。
- **FFI 边界测试**：版本校验、句柄创建/销毁泄漏检查、panic 捕获转 JSON 错误、并发取消压测。
- **C# 单元测试**：DTO 序列化契约、事件合帧节流、`ViewModel` 状态流转与错误处理。

---

## 6. 分阶段开发路线图（Milestones）

| 阶段 | 主要交付物 | 验收标准 |
|---|---|---|
| **M0：骨架与双端打通** | Cargo Workspace、`desktop/` .NET 9 Solution、`jnovel-ffi` 最小 `ping`/`version`、`csbindgen`、`scripts/build-dev.ps1` | Windows 下 `cargo build` + `dotnet build` 一键编译通过；桌面空白窗口成功调用 Rust 并显示版本 |
| **M1：核心层 (`jnovel-core`)** | 模型与 `NovelSource` Trait、HTTP + 编码探测 + 代理 + 限速、智能输入解析 + SSRF 防护、JSONL 断点缓存、任务调度、配置与日志脱敏 | `cargo test -p jnovel-core` 全绿（含中断恢复与 GBK/Big5 探测测试） |
| **M2：导出引擎 (`jnovel-export`)** | `ContentCleaner`、`zhconv`、`safe_fs_name`、单/分章 TXT、EPUB 3.0（双导航 + Kindle 修正 + 图片内嵌 + Zip-Slip 防护） | 单测校验 EPUB 结构合法、无双转义、Windows 特殊文件名安全 |
| **M3：书源引擎 (`jnovel-sources`)** | `RuleEngine`（Schema v1 + `boa_engine` 沙箱 + 聚合搜索排序）、`TomatoSource`、`BulkArchivePipeline` + `QimaoSkeleton` + 规则模板 | 本地 Mock Server 端到端通过规则抓书、Tomato 分组/二分重试、加密 ZIP 解密导出 |
| **M4：FFI 协议层 (`jnovel-ffi`)** | 全量 JSON 命令与事件回调、节流、`SafeHandle` 与 `csbindgen` 刷新、契约文档 | FFI 集成与并发取消测试通过，无内存泄漏与跨边界 panic |
| **M5：C# 桌面客户端 (`desktop/`)** | 7 大视图、MVVM 状态流、虚拟化、剪贴板/系统打开/主题/回收站删除、规则编辑器与端到端联调 | 可完整执行：输入/搜索 → 预览选章 → 并发下载/暂停/续传 → 导出 TXT/EPUB3 → 书库管理与更新检测 |
| **M6：发布与回归** | `scripts/publish-win-x64.ps1`、自包含发布包、离线启动验收、使用手册与规则编写文档 | 干净 Windows 目录双击启动，无外网遥测，核心流程稳定 |

> **二期增强（M6 后按需排期）**：PDF（A5 中文避头尾折行）、离线 HTML ZIP、Edge TTS 有声书、`rquickjs` 备选引擎、轻量 `jnovel-cli` / 本地 Web UI、Windows DPAPI 凭据加密、macOS/Linux Avalonia 打包。

---

> **已确认选型**：**Avalonia UI 11 + FluentAvaloniaUI**（跨平台） · **`jnovel-ffi`**（`cdylib` + `csbindgen` + JSON 事件回调） · **`boa_engine`**（纯 Rust JS 沙箱） · 协议暂按 MIT（可按需切换 Apache-2.0）。

## 7. 决策记录

1. **C# 桌面框架**：已确认 **Avalonia UI 11 + FluentAvaloniaUI**（跨平台、现代 Fluent 外观、纯 NuGet 无需额外 Workload）。
2. **Rust ↔ C# 桥接**：已确认 **`jnovel-ffi`**（`cdylib` + `csbindgen` + C ABI + JSON 信封与节流回调）。
3. **规则 JS 沙箱**：已确认纯 Rust **`boa_engine`**（Windows MSVC 零 C 工具链编译风险）。
4. **开源协议**：暂按 **MIT**（如需改为 Apache-2.0 可随时调整）。

当前 **M0–M6 一期交付已完成**，详见 [README.md](README.md)：

- [x] **M0**：Cargo Workspace + .NET 9 Avalonia 11 + `jnovel-ffi` (`csbindgen`) 连通性与首次提交（`8abc5a9`）
- [x] **M1 (`jnovel-core`)**：编码探测、智能输入与 SSRF/Zip-Slip 防护、HTTP 限速退避、JSONL 断点续传、AES-128-CBC 缓存包流水线、任务调度与日志脱敏（`6adec65`，19/19 单测通过）
- [x] **M2 (`jnovel-export`)**：DOM 清洗与实体保留、`zhconv` 简繁转换、安全文件名、单/分章 TXT、EPUB 3.0 双导航与图片嗅探（`6adec65`，9/9 单测通过）
- [x] **M3 (`jnovel-sources`)**：Schema v1 JSON 规则引擎（`boa_engine` 沙箱 + 聚合搜索排序）、Tomato 适配器、七猫缓存包骨架与本地 Mock 全链路集成测试（`a3eecd8`，8/8 单测与集成测试通过）
- [x] **M4 (`jnovel-ffi`)**：全量 JSON 命令、事件节流回调与 `csbindgen` 绑定（`230fc22`，3/3 Rust FFI 测试通过）
- [x] **M5 (`desktop/`)**：Avalonia 11 + FluentAvaloniaUI 6 大视图、批量事件合帧与 FFI 端到端测试（`230fc22`，3/3 .NET 集成测试通过，启动冒烟验证通过）
- [x] **M6**：发布脚本 `scripts/publish-win-x64.ps1`、`README.md` 与收尾验证
