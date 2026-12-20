using System.Text.Json.Serialization;

namespace Jnovel.Contracts;

public sealed record NetworkConfigDto
{
    [JsonPropertyName("timeout_ms")]
    public ulong TimeoutMs { get; init; } = 15_000;

    [JsonPropertyName("max_retries")]
    public uint MaxRetries { get; init; } = 3;

    [JsonPropertyName("min_interval_ms")]
    public ulong MinIntervalMs { get; init; } = 200;

    [JsonPropertyName("max_interval_ms")]
    public ulong MaxIntervalMs { get; init; } = 500;

    [JsonPropertyName("proxy_url")]
    public string ProxyUrl { get; init; } = string.Empty;

    [JsonPropertyName("allow_private_network")]
    public bool AllowPrivateNetwork { get; init; }
}

public sealed record SchedulerConfigDto
{
    [JsonPropertyName("max_concurrent_tasks")]
    public int MaxConcurrentTasks { get; init; } = 2;

    [JsonPropertyName("progress_throttle_ms")]
    public ulong ProgressThrottleMs { get; init; } = 100;
}

public sealed record ExportConfigDto
{
    [JsonPropertyName("default_format")]
    public string DefaultFormat { get; init; } = "epub";

    [JsonPropertyName("txt_encoding")]
    public string TxtEncoding { get; init; } = "utf-8";

    [JsonPropertyName("chinese_conversion")]
    public string ChineseConversion { get; init; } = "keep";

    [JsonPropertyName("first_line_indent_em")]
    public float FirstLineIndentEm { get; init; } = 2.0f;

    [JsonPropertyName("embed_images")]
    public bool EmbedImages { get; init; } = true;

    [JsonPropertyName("archive_existing")]
    public bool ArchiveExisting { get; init; } = true;
}

public sealed record TomatoSourceConfigDto
{
    [JsonPropertyName("enabled")]
    public bool Enabled { get; init; } = true;

    [JsonPropertyName("api_endpoints")]
    public List<string> ApiEndpoints { get; init; } = [];

    [JsonPropertyName("directory_interval_ms")]
    public ulong DirectoryIntervalMs { get; init; } = 800;
}

public sealed record QimaoSourceConfigDto
{
    [JsonPropertyName("enabled")]
    public bool Enabled { get; init; }

    [JsonPropertyName("api_base_url")]
    public string ApiBaseUrl { get; init; } = string.Empty;

    [JsonPropertyName("chapter_api_base_url")]
    public string ChapterApiBaseUrl { get; init; } = string.Empty;

    [JsonPropertyName("decrypt_key_hex")]
    public string DecryptKeyHex { get; init; } = string.Empty;

    [JsonPropertyName("base64_encoded_payload")]
    public bool Base64EncodedPayload { get; init; }
}

public sealed record SourcesConfigDto
{
    [JsonPropertyName("tomato")]
    public TomatoSourceConfigDto Tomato { get; init; } = new();

    [JsonPropertyName("qimao")]
    public QimaoSourceConfigDto Qimao { get; init; } = new();

    [JsonPropertyName("rule_paths")]
    public List<string> RulePaths { get; init; } = ["./config/rules"];

    [JsonPropertyName("disabled_rule_ids")]
    public List<string> DisabledRuleIds { get; init; } = [];
}

public sealed record JnovelConfigDto
{
    [JsonPropertyName("data_dir")]
    public string DataDir { get; init; } = "./data";

    [JsonPropertyName("download_dir")]
    public string DownloadDir { get; init; } = "./downloads";

    [JsonPropertyName("log_level")]
    public string LogLevel { get; init; } = "info";

    [JsonPropertyName("theme")]
    public string Theme { get; init; } = "default";

    [JsonPropertyName("network")]
    public NetworkConfigDto Network { get; init; } = new();

    [JsonPropertyName("scheduler")]
    public SchedulerConfigDto Scheduler { get; init; } = new();

    [JsonPropertyName("export")]
    public ExportConfigDto Export { get; init; } = new();

    [JsonPropertyName("sources")]
    public SourcesConfigDto Sources { get; init; } = new();
}

public sealed record EngineResponseDto<T>
{
    [JsonPropertyName("ok")]
    public bool Ok { get; init; }

    [JsonPropertyName("api_version")]
    public uint ApiVersion { get; init; }

    [JsonPropertyName("data")]
    public T? Data { get; init; }

    [JsonPropertyName("error")]
    public EngineErrorDto? Error { get; init; }
}

public sealed record EngineErrorDto
{
    [JsonPropertyName("code")]
    public string Code { get; init; } = string.Empty;

    [JsonPropertyName("message")]
    public string Message { get; init; } = string.Empty;
}

public sealed record PingResultDto
{
    [JsonPropertyName("pong")]
    public bool Pong { get; init; }

    [JsonPropertyName("engine_version")]
    public string EngineVersion { get; init; } = string.Empty;

    [JsonPropertyName("rust_edition")]
    public string RustEdition { get; init; } = string.Empty;

    [JsonPropertyName("js_sandbox")]
    public string JsSandbox { get; init; } = string.Empty;

    [JsonPropertyName("bridge")]
    public string Bridge { get; init; } = string.Empty;

    [JsonPropertyName("data_dir")]
    public string DataDir { get; init; } = string.Empty;

    [JsonPropertyName("download_dir")]
    public string DownloadDir { get; init; } = string.Empty;

    [JsonPropertyName("max_concurrent_tasks")]
    public int MaxConcurrentTasks { get; init; }

    [JsonPropertyName("source_count")]
    public int SourceCount { get; init; }
}

public sealed record ParsedInputDto
{
    [JsonPropertyName("kind")]
    public string Kind { get; init; } = string.Empty;

    [JsonPropertyName("source_id")]
    public string? SourceId { get; init; }

    [JsonPropertyName("book_id")]
    public string? BookId { get; init; }

    [JsonPropertyName("normalized_url")]
    public string? NormalizedUrl { get; init; }

    [JsonPropertyName("url")]
    public string? Url { get; init; }

    [JsonPropertyName("id")]
    public string? Id { get; init; }

    [JsonPropertyName("candidate_sources")]
    public List<string>? CandidateSources { get; init; }

    [JsonPropertyName("text")]
    public string? Text { get; init; }
}

public sealed record ParseInputResultDto
{
    [JsonPropertyName("parsed")]
    public ParsedInputDto Parsed { get; init; } = new();
}

public sealed record SourceCapabilitiesDto
{
    [JsonPropertyName("search")]
    public bool Search { get; init; }

    [JsonPropertyName("book_detail")]
    public bool BookDetail { get; init; }

    [JsonPropertyName("per_chapter")]
    public bool PerChapter { get; init; }

    [JsonPropertyName("bulk_archive")]
    public bool BulkArchive { get; init; }

    [JsonPropertyName("covers")]
    public bool Covers { get; init; }

    [JsonPropertyName("needs_proxy")]
    public bool NeedsProxy { get; init; }

    [JsonPropertyName("supports_resume")]
    public bool SupportsResume { get; init; }
}

public sealed record SourceInfoDto
{
    [JsonPropertyName("id")]
    public string Id { get; init; } = string.Empty;

    [JsonPropertyName("name")]
    public string Name { get; init; } = string.Empty;

    [JsonPropertyName("kind")]
    public string Kind { get; init; } = string.Empty;

    [JsonPropertyName("enabled")]
    public bool Enabled { get; init; }

    [JsonPropertyName("configured")]
    public bool Configured { get; init; }

    [JsonPropertyName("capabilities")]
    public SourceCapabilitiesDto Capabilities { get; init; } = new();

    [JsonPropertyName("note")]
    public string Note { get; init; } = string.Empty;
}

public sealed record SourcesListResultDto
{
    [JsonPropertyName("sources")]
    public List<SourceInfoDto> Sources { get; init; } = [];

    [JsonPropertyName("warnings")]
    public List<string> Warnings { get; init; } = [];
}

public sealed record SearchHitDto
{
    [JsonPropertyName("source_id")]
    public string SourceId { get; init; } = string.Empty;

    [JsonPropertyName("book_id")]
    public string BookId { get; init; } = string.Empty;

    [JsonPropertyName("title")]
    public string Title { get; init; } = string.Empty;

    [JsonPropertyName("author")]
    public string Author { get; init; } = string.Empty;

    [JsonPropertyName("category")]
    public string? Category { get; init; }

    [JsonPropertyName("latest_chapter")]
    public string? LatestChapter { get; init; }

    [JsonPropertyName("status")]
    public string? Status { get; init; }

    [JsonPropertyName("word_count")]
    public string? WordCount { get; init; }

    [JsonPropertyName("cover_url")]
    public string? CoverUrl { get; init; }

    [JsonPropertyName("url")]
    public string? Url { get; init; }

    [JsonPropertyName("score")]
    public float Score { get; init; }
}

public sealed record SearchErrorDto
{
    [JsonPropertyName("source_id")]
    public string SourceId { get; init; } = string.Empty;

    [JsonPropertyName("error")]
    public string Error { get; init; } = string.Empty;
}

public sealed record SearchResultDto
{
    [JsonPropertyName("hits")]
    public List<SearchHitDto> Hits { get; init; } = [];

    [JsonPropertyName("errors")]
    public List<SearchErrorDto> Errors { get; init; } = [];
}

public sealed record BookDetailDto
{
    [JsonPropertyName("source_id")]
    public string SourceId { get; init; } = string.Empty;

    [JsonPropertyName("book_id")]
    public string BookId { get; init; } = string.Empty;

    [JsonPropertyName("title")]
    public string Title { get; init; } = string.Empty;

    [JsonPropertyName("author")]
    public string Author { get; init; } = string.Empty;

    [JsonPropertyName("intro")]
    public string Intro { get; init; } = string.Empty;

    [JsonPropertyName("category")]
    public string? Category { get; init; }

    [JsonPropertyName("status")]
    public string? Status { get; init; }

    [JsonPropertyName("latest_chapter")]
    public string? LatestChapter { get; init; }

    [JsonPropertyName("cover_url")]
    public string? CoverUrl { get; init; }

    [JsonPropertyName("word_count")]
    public ulong? WordCount { get; init; }
}

public sealed record BookDetailResultDto
{
    [JsonPropertyName("detail")]
    public BookDetailDto Detail { get; init; } = new();
}

public sealed record ChapterRefDto
{
    [JsonPropertyName("id")]
    public string Id { get; init; } = string.Empty;

    [JsonPropertyName("index")]
    public int Index { get; init; }

    [JsonPropertyName("title")]
    public string Title { get; init; } = string.Empty;

    [JsonPropertyName("volume")]
    public string? Volume { get; init; }

    [JsonPropertyName("url")]
    public string? Url { get; init; }
}

public sealed record BookTocResultDto
{
    [JsonPropertyName("chapters")]
    public List<ChapterRefDto> Chapters { get; init; } = [];
}

public sealed record DownloadRangeDto
{
    [JsonPropertyName("kind")]
    public string Kind { get; init; } = "all";

    [JsonPropertyName("start")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public int? Start { get; init; }

    [JsonPropertyName("end")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public int? End { get; init; }

    [JsonPropertyName("count")]
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public int? Count { get; init; }
}

public sealed record TaskSubmitRequestDto
{
    public string SourceId { get; init; } = string.Empty;
    public string BookId { get; init; } = string.Empty;
    public string? Url { get; init; }
    public string Format { get; init; } = "epub";
    public string Conversion { get; init; } = "keep";
    public string TxtEncoding { get; init; } = "utf-8";
    public string? OutputDir { get; init; }
    public string Mode { get; init; } = "resume";
    public DownloadRangeDto Range { get; init; } = new();
    public bool EmbedImages { get; init; } = true;
    public bool ArchiveExisting { get; init; } = true;
}

public sealed record TaskSnapshotDto
{
    [JsonPropertyName("task_id")]
    public string TaskId { get; init; } = string.Empty;

    [JsonPropertyName("label")]
    public string Label { get; init; } = string.Empty;

    [JsonPropertyName("source_id")]
    public string SourceId { get; init; } = string.Empty;

    [JsonPropertyName("book_id")]
    public string BookId { get; init; } = string.Empty;

    [JsonPropertyName("state")]
    public string State { get; init; } = string.Empty;

    [JsonPropertyName("stage")]
    public string Stage { get; init; } = string.Empty;

    [JsonPropertyName("current")]
    public ulong Current { get; init; }

    [JsonPropertyName("total")]
    public ulong Total { get; init; }

    [JsonPropertyName("percent")]
    public float Percent { get; init; }

    [JsonPropertyName("message")]
    public string Message { get; init; } = string.Empty;

    [JsonPropertyName("output_path")]
    public string? OutputPath { get; init; }

    [JsonPropertyName("error")]
    public string? Error { get; init; }
}

public sealed record TaskListResultDto
{
    [JsonPropertyName("tasks")]
    public List<TaskSnapshotDto> Tasks { get; init; } = [];
}

public sealed record LibraryBookSummaryDto
{
    [JsonPropertyName("source_id")]
    public string SourceId { get; init; } = string.Empty;

    [JsonPropertyName("book_id")]
    public string BookId { get; init; } = string.Empty;

    [JsonPropertyName("title")]
    public string Title { get; init; } = string.Empty;

    [JsonPropertyName("author")]
    public string Author { get; init; } = string.Empty;

    [JsonPropertyName("cached_ok")]
    public int CachedOk { get; init; }

    [JsonPropertyName("cached_failed")]
    public int CachedFailed { get; init; }

    [JsonPropertyName("total_chapters")]
    public int TotalChapters { get; init; }

    [JsonPropertyName("latest_chapter")]
    public string? LatestChapter { get; init; }

    [JsonPropertyName("last_exported_path")]
    public string? LastExportedPath { get; init; }

    [JsonPropertyName("last_export_format")]
    public string? LastExportFormat { get; init; }

    [JsonPropertyName("ignore_updates")]
    public bool IgnoreUpdates { get; init; }
}

public sealed record LibraryListResultDto
{
    [JsonPropertyName("books")]
    public List<LibraryBookSummaryDto> Books { get; init; } = [];
}

public sealed record LibraryUpdateItemDto
{
    [JsonPropertyName("source_id")]
    public string SourceId { get; init; } = string.Empty;

    [JsonPropertyName("book_id")]
    public string BookId { get; init; } = string.Empty;

    [JsonPropertyName("title")]
    public string Title { get; init; } = string.Empty;

    [JsonPropertyName("cached_ok")]
    public int CachedOk { get; init; }

    [JsonPropertyName("cached_failed")]
    public int CachedFailed { get; init; }

    [JsonPropertyName("local_known_total")]
    public int LocalKnownTotal { get; init; }

    [JsonPropertyName("remote_total")]
    public int RemoteTotal { get; init; }

    [JsonPropertyName("new_count")]
    public int NewCount { get; init; }

    [JsonPropertyName("has_update")]
    public bool HasUpdate { get; init; }

    [JsonPropertyName("from_cache")]
    public bool FromCache { get; init; }

    [JsonPropertyName("error")]
    public string? Error { get; init; }
}

public sealed record LibraryUpdatesResultDto
{
    [JsonPropertyName("updates")]
    public List<LibraryUpdateItemDto> Updates { get; init; } = [];
}

public sealed record SourceLatencyResultDto
{
    [JsonPropertyName("source_id")]
    public string SourceId { get; init; } = string.Empty;

    [JsonPropertyName("ok")]
    public bool Ok { get; init; }

    [JsonPropertyName("latency_ms")]
    public ulong? LatencyMs { get; init; }

    [JsonPropertyName("error")]
    public string? Error { get; init; }
}

public sealed record LatencyTestListDto
{
    [JsonPropertyName("results")]
    public List<SourceLatencyResultDto> Results { get; init; } = [];
}

public sealed record RuleCheckDto
{
    [JsonPropertyName("id")]
    public string Id { get; init; } = string.Empty;

    [JsonPropertyName("name")]
    public string Name { get; init; } = string.Empty;

    [JsonPropertyName("valid")]
    public bool Valid { get; init; }

    [JsonPropertyName("errors")]
    public List<string> Errors { get; init; } = [];
}

public sealed record RuleValidateResultDto
{
    [JsonPropertyName("valid")]
    public bool Valid { get; init; }

    [JsonPropertyName("rules")]
    public List<RuleCheckDto> Rules { get; init; } = [];
}

public sealed record RuleSaveResultDto
{
    [JsonPropertyName("saved_files")]
    public List<string> SavedFiles { get; init; } = [];

    [JsonPropertyName("warnings")]
    public List<string> Warnings { get; init; } = [];
}

public sealed record ConfigGetResultDto
{
    [JsonPropertyName("config")]
    public JnovelConfigDto Config { get; init; } = new();
}

public sealed record ConfigSetResultDto
{
    [JsonPropertyName("saved")]
    public bool Saved { get; init; }

    [JsonPropertyName("warnings")]
    public List<string> Warnings { get; init; } = [];
}

public sealed record HistoryEntryDto
{
    [JsonPropertyName("timestamp_ms")]
    public ulong TimestampMs { get; init; }

    [JsonPropertyName("source_id")]
    public string SourceId { get; init; } = string.Empty;

    [JsonPropertyName("book_id")]
    public string BookId { get; init; } = string.Empty;

    [JsonPropertyName("title")]
    public string Title { get; init; } = string.Empty;

    [JsonPropertyName("author")]
    public string Author { get; init; } = string.Empty;

    [JsonPropertyName("format")]
    public string Format { get; init; } = string.Empty;

    [JsonPropertyName("output_path")]
    public string OutputPath { get; init; } = string.Empty;

    [JsonPropertyName("chapters_ok")]
    public int ChaptersOk { get; init; }

    [JsonPropertyName("chapters_failed")]
    public int ChaptersFailed { get; init; }
}

public sealed record HistoryListResultDto
{
    [JsonPropertyName("history")]
    public List<HistoryEntryDto> History { get; init; } = [];
}

public sealed record LogEntryDto
{
    [JsonPropertyName("timestamp_ms")]
    public ulong TimestampMs { get; init; }

    [JsonPropertyName("level")]
    public string Level { get; init; } = string.Empty;

    [JsonPropertyName("target")]
    public string Target { get; init; } = string.Empty;

    [JsonPropertyName("message")]
    public string Message { get; init; } = string.Empty;
}

public sealed record LogsRecentResultDto
{
    [JsonPropertyName("logs")]
    public List<LogEntryDto> Logs { get; init; } = [];
}

public sealed record ExportFormatInfoDto
{
    [JsonPropertyName("id")]
    public string Id { get; init; } = string.Empty;

    [JsonPropertyName("label")]
    public string Label { get; init; } = string.Empty;

    [JsonPropertyName("extension")]
    public string Extension { get; init; } = string.Empty;

    [JsonPropertyName("description")]
    public string Description { get; init; } = string.Empty;
}

public sealed record FormatsListResultDto
{
    [JsonPropertyName("formats")]
    public List<ExportFormatInfoDto> Formats { get; init; } = [];
}

public sealed record SmokeTaskResultDto
{
    [JsonPropertyName("task_id")]
    public string TaskId { get; init; } = string.Empty;
}

public sealed record EngineEventDto
{
    [JsonPropertyName("kind")]
    public string Kind { get; init; } = string.Empty;

    [JsonPropertyName("task_id")]
    public string? TaskId { get; init; }

    [JsonPropertyName("label")]
    public string? Label { get; init; }

    [JsonPropertyName("total_steps")]
    public ulong? TotalSteps { get; init; }

    [JsonPropertyName("stage")]
    public string? Stage { get; init; }

    [JsonPropertyName("current")]
    public ulong? Current { get; init; }

    [JsonPropertyName("total")]
    public ulong? Total { get; init; }

    [JsonPropertyName("percent")]
    public float? Percent { get; init; }

    [JsonPropertyName("message")]
    public string? Message { get; init; }

    [JsonPropertyName("summary")]
    public string? Summary { get; init; }

    [JsonPropertyName("output_path")]
    public string? OutputPath { get; init; }

    [JsonPropertyName("reason")]
    public string? Reason { get; init; }

    [JsonPropertyName("error")]
    public string? Error { get; init; }

    [JsonPropertyName("level")]
    public string? Level { get; init; }

    [JsonPropertyName("target")]
    public string? Target { get; init; }
}
