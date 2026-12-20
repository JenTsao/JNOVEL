using System.Text.Json.Serialization;

namespace Jnovel.Contracts;

public sealed record EngineConfigDto
{
    [JsonPropertyName("data_dir")]
    public string DataDir { get; init; } = "./data";

    [JsonPropertyName("download_dir")]
    public string DownloadDir { get; init; } = "./downloads";

    [JsonPropertyName("log_level")]
    public string LogLevel { get; init; } = "info";

    [JsonPropertyName("max_concurrent_tasks")]
    public int MaxConcurrentTasks { get; init; } = 2;

    [JsonPropertyName("progress_throttle_ms")]
    public ulong ProgressThrottleMs { get; init; } = 100;

    [JsonPropertyName("proxy_url")]
    public string ProxyUrl { get; init; } = string.Empty;

    [JsonPropertyName("allow_private_network")]
    public bool AllowPrivateNetwork { get; init; }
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

public sealed record TaskCancelResultDto
{
    [JsonPropertyName("task_id")]
    public string TaskId { get; init; } = string.Empty;

    [JsonPropertyName("cancelled")]
    public bool Cancelled { get; init; }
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

    [JsonPropertyName("reason")]
    public string? Reason { get; init; }

    [JsonPropertyName("error")]
    public string? Error { get; init; }

    [JsonPropertyName("level")]
    public string? Level { get; init; }

    [JsonPropertyName("target")]
    public string? Target { get; init; }
}
