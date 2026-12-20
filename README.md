# Jnovel

**Rust 核心引擎 + C# (.NET 9 / Avalonia 11) 跨平台桌面小说下载与电子书导出工具。**

采用净室架构融合以下三个参考项目的核心思路（参考仓库位于 `3apart/`，已被 `.gitignore` 排除，不参与构建）：

- **Tomato-Novel-Downloader**（MIT）：借鉴追加式 JSONL 断点续传缓存、稳定 `<book_id>` 目录、动态批分组与坏章二分重试隔离、EPUB 3.0 Kindle/Calibre 兼容修正（无 `ibooks.display-options.xml`）。在此致谢原作者 `zhongbai2333` 及相关贡献者。
- **so-novel**（AGPL-3.0）：**净室重写**其通用 JSON 书源规则概念（`og:*` 兜底、CSS/轻量 XPath + 链式转换、多源聚合搜索相似度排序）；已**彻底剔除**隐藏启动遥测、`System.exit(1)`、无鉴权 GET 删除、硬编码代理与 Javet/V8 重运行时（改用纯 Rust `boa_engine` 沙箱）。
- **swiftcat-downloader-flutter**（SSLA 1.0）：**净室重写**其整书缓存 ZIP 4 阶段流水线（下载 → 安全解压 → 可插拔解密 → 导出）与单框智能输入交互；**不包含**任何硬编码私有 App 签名或解密密钥，并修复了 Zip-Slip 与 XML 双转义问题。

---

## 架构概览

| 层级 | 目录 | 职责 |
|---|---|---|
| 核心引擎 | `crates/jnovel-core` | `NovelSource` Trait、HTTP（`rustls` + 代理 + 软限流退避）、自动编码探测（UTF-8 / GBK / GB18030 / Big5）、智能输入解析、SSRF/Zip-Slip 防护、日志脱敏、JSONL 断点缓存、AES-128-CBC 缓存包流水线、任务调度器 |
| 导出引擎 | `crates/jnovel-export` | DOM 正文清洗（保留合法实体、过滤 PUA 与广告、去重复标题）、`zhconv` 简繁转换、Windows 安全文件名、单/分章 TXT、EPUB 3.0（首位无压缩 `mimetype`、`nav.xhtml` + `toc.ncx`、单次 XML 转义、图片 magic bytes 嗅探） |
| 书源引擎 | `crates/jnovel-sources` | Schema v1 JSON 规则引擎（`scraper` CSS + 轻量 XPath + 纯 Rust `boa_engine` JS 沙箱 + `@base64:decode`）、多源聚合搜索排序、Tomato 网页目录 + `api_endpoints` 轮询池、七猫缓存包骨架（零硬编码密钥） |
| FFI 桥接 | `crates/jnovel-ffi` | `cdylib` 稳定 C ABI（`api_version = 1`）、全入口 `catch_unwind` panic 隔离、节流 JSON 事件回调、`csbindgen` 自动生成 C# P/Invoke |
| 桌面端 | `desktop/` | `.NET 9` + **Avalonia UI 11.3 + FluentAvaloniaUI 2.4.1** + `CommunityToolkit.Mvvm`，含聚合搜索、书籍详情、下载任务、本地书库、书源规则编辑器、设置与脱敏日志 6 大视图 |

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
```

## 书源配置说明

1. **通用 JSON 规则（Schema v1）**：参考 [config/rules/rule-template.json](config/rules/rule-template.json)，可在应用“书源规则”页直接校验、保存并热加载。所有时间字段统一为**毫秒（`*_ms`）**。
2. **番茄小说（Tomato）**：网页元数据与目录直接解析；正文抓取请在“书源规则”页填写第三方 `api_endpoints` 地址（每行一个）。
3. **七猫缓存包骨架**：默认关闭且不含任何私有签名盐或硬编码 AES 密钥；仅当用户自行填写 `api_base_url`、`chapter_api_base_url` 与 32 位十六进制 `decrypt_key_hex` 后才会启用。

## 安全与隐私承诺

- **零遥测**：不包含任何启动统计、匿名上报或强制联网行为。
- **SSRF 防护**：默认拒绝回环、私网、链路本地地址（仅在手动开启调试选项时放行）。
- **Zip-Slip & Zip Bomb 防护**：规范化路径前缀校验、拒绝符号链接、限制条目数与解压总大小。
- **JS 沙箱**：`boa_engine` 纯 Rust 上下文，设置循环步数与栈上限，无文件/网络/进程访问权限。
- **脱敏日志**：自动脱敏 `Cookie`、`Authorization`、代理密码、Token 与解密密钥。

## 许可证

本项目暂按 **MIT** 协议组织（如后续需要切换为 Apache-2.0，可直接更新协议文件与 Workspace 元数据）。
