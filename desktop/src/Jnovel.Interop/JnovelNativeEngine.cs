using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading.Channels;
using Jnovel.Contracts;
using Jnovel.Interop.Native;

namespace Jnovel.Interop;

public sealed class JnovelNativeEngine : IJnovelEngine
{
    public const uint ExpectedApiVersion = 1;

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNameCaseInsensitive = true
    };

    private readonly JnovelEngineHandle _handle;
    private readonly Channel<EngineEventDto> _events;
    private readonly NativeMethods.jnovel_engine_create_event_cb_delegate _eventDelegate;
    private readonly GCHandle _selfHandle;
    private int _disposed;

    public uint ApiVersion { get; }

    public ChannelReader<EngineEventDto> Events => _events.Reader;

    private unsafe JnovelNativeEngine(JnovelConfigDto? config)
    {
        var nativeVersion = NativeMethods.jnovel_api_version();
        if (nativeVersion != ExpectedApiVersion)
        {
            throw new InvalidOperationException(
                $"Jnovel ABI version mismatch: expected {ExpectedApiVersion}, got {nativeVersion}.");
        }
        ApiVersion = nativeVersion;

        _events = Channel.CreateUnbounded<EngineEventDto>(new UnboundedChannelOptions
        {
            SingleReader = false,
            SingleWriter = false
        });
        _eventDelegate = OnNativeEvent;
        _selfHandle = GCHandle.Alloc(this);

        var configJson = config is null ? null : JsonSerializer.Serialize(config, JsonOptions);
        JnovelEngine* rawPtr;
        if (configJson is null)
        {
            rawPtr = NativeMethods.jnovel_engine_create(
                null,
                _eventDelegate,
                GCHandle.ToIntPtr(_selfHandle).ToPointer());
        }
        else
        {
            var utf8 = Encoding.UTF8.GetBytes(configJson + "\0");
            fixed (byte* pCfg = utf8)
            {
                rawPtr = NativeMethods.jnovel_engine_create(
                    pCfg,
                    _eventDelegate,
                    GCHandle.ToIntPtr(_selfHandle).ToPointer());
            }
        }

        if (rawPtr is null)
        {
            _selfHandle.Free();
            throw new InvalidOperationException("Failed to initialize native Jnovel Rust engine.");
        }

        _handle = new JnovelEngineHandle(rawPtr);
    }

    public static JnovelNativeEngine Create(JnovelConfigDto? config = null) => new(config);

    public Task<PingResultDto> PingAsync(CancellationToken cancellationToken = default) =>
        InvokeAsync<PingResultDto>(new { cmd = "ping" }, cancellationToken);

    public async Task<ParsedInputDto> ParseInputAsync(string raw, CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<ParseInputResultDto>(new { cmd = "parse_input", raw }, cancellationToken);
        return res.Parsed;
    }

    public Task<SearchResultDto> SearchAsync(
        string query,
        int limit = 30,
        bool filterNoise = true,
        string? sourceId = null,
        CancellationToken cancellationToken = default) =>
        InvokeAsync<SearchResultDto>(
            new { cmd = "search", query, limit, filter_noise = filterNoise, source_id = sourceId },
            cancellationToken);

    public async Task<BookDetailDto> GetBookDetailAsync(
        string sourceId,
        string bookId,
        string? url = null,
        CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<BookDetailResultDto>(
            new { cmd = "book_detail", source_id = sourceId, book_id = bookId, url },
            cancellationToken);
        return res.Detail;
    }

    public async Task<IReadOnlyList<ChapterRefDto>> GetBookTocAsync(
        string sourceId,
        string bookId,
        string? url = null,
        CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<BookTocResultDto>(
            new { cmd = "book_toc", source_id = sourceId, book_id = bookId, url },
            cancellationToken);
        return res.Chapters;
    }

    public async Task<string> SubmitDownloadTaskAsync(
        TaskSubmitRequestDto request,
        CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<SmokeTaskResultDto>(new
        {
            cmd = "task_submit",
            source_id = request.SourceId,
            book_id = request.BookId,
            url = request.Url,
            format = request.Format,
            conversion = request.Conversion,
            txt_encoding = request.TxtEncoding,
            output_dir = request.OutputDir,
            mode = request.Mode,
            range = request.Range,
            embed_images = request.EmbedImages,
            archive_existing = request.ArchiveExisting
        }, cancellationToken);
        return res.TaskId;
    }

    public async Task<bool> PauseTaskAsync(string taskId, CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<JsonElement>(new { cmd = "task_pause", task_id = taskId }, cancellationToken);
        return res.TryGetProperty("paused", out var p) && p.GetBoolean();
    }

    public async Task<bool> ResumeTaskAsync(string taskId, CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<JsonElement>(new { cmd = "task_resume", task_id = taskId }, cancellationToken);
        return res.TryGetProperty("resumed", out var r) && r.GetBoolean();
    }

    public unsafe bool CancelTask(string taskId)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(taskId);
        if (Volatile.Read(ref _disposed) != 0)
        {
            return false;
        }

        var addedRef = false;
        try
        {
            _handle.DangerousAddRef(ref addedRef);
            var utf8 = Encoding.UTF8.GetBytes(taskId + "\0");
            fixed (byte* pId = utf8)
            {
                return NativeMethods.jnovel_cancel_task(_handle.AsPointer(), pId) == 1;
            }
        }
        finally
        {
            if (addedRef)
            {
                _handle.DangerousRelease();
            }
        }
    }

    public async Task<IReadOnlyList<TaskSnapshotDto>> GetTasksAsync(CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<TaskListResultDto>(new { cmd = "task_list" }, cancellationToken);
        return res.Tasks;
    }

    public async Task<IReadOnlyList<LibraryBookSummaryDto>> GetLibraryAsync(CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<LibraryListResultDto>(new { cmd = "library_list" }, cancellationToken);
        return res.Books;
    }

    public async Task<IReadOnlyList<LibraryUpdateItemDto>> CheckLibraryUpdatesAsync(
        string? sourceId = null,
        string? bookId = null,
        CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<LibraryUpdatesResultDto>(
            new { cmd = "library_check_updates", source_id = sourceId, book_id = bookId },
            cancellationToken);
        return res.Updates;
    }

    public async Task SetIgnoreUpdatesAsync(
        string sourceId,
        string bookId,
        bool ignore,
        CancellationToken cancellationToken = default)
    {
        await InvokeAsync<JsonElement>(
            new { cmd = "library_set_ignore_updates", source_id = sourceId, book_id = bookId, ignore },
            cancellationToken);
    }

    public async Task DeleteLibraryBookAsync(
        string sourceId,
        string bookId,
        CancellationToken cancellationToken = default)
    {
        await InvokeAsync<JsonElement>(
            new { cmd = "library_delete", source_id = sourceId, book_id = bookId },
            cancellationToken);
    }

    public Task<SourcesListResultDto> GetSourcesResultAsync(CancellationToken cancellationToken = default) =>
        InvokeAsync<SourcesListResultDto>(new { cmd = "sources_list" }, cancellationToken);

    public async Task<IReadOnlyList<SourceInfoDto>> GetSourcesAsync(CancellationToken cancellationToken = default)
    {
        var res = await GetSourcesResultAsync(cancellationToken);
        return res.Sources;
    }

    public async Task<IReadOnlyList<SourceLatencyResultDto>> TestSourceLatencyAsync(
        string? sourceId = null,
        CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<LatencyTestListDto>(
            new { cmd = "sources_test_latency", source_id = sourceId },
            cancellationToken);
        return res.Results;
    }

    public Task<RuleValidateResultDto> ValidateRuleJsonAsync(
        string rawJson,
        CancellationToken cancellationToken = default) =>
        InvokeAsync<RuleValidateResultDto>(
            new { cmd = "sources_import_validate", raw_json = rawJson },
            cancellationToken);

    public Task<RuleSaveResultDto> SaveRuleJsonAsync(
        string rawJson,
        CancellationToken cancellationToken = default) =>
        InvokeAsync<RuleSaveResultDto>(
            new { cmd = "sources_save_rule", raw_json = rawJson },
            cancellationToken);

    public async Task SetSourceEnabledAsync(
        string sourceId,
        bool enabled,
        CancellationToken cancellationToken = default)
    {
        await InvokeAsync<JsonElement>(
            new { cmd = "sources_set_enabled", source_id = sourceId, enabled },
            cancellationToken);
    }

    public async Task<IReadOnlyList<ExportFormatInfoDto>> GetFormatsAsync(CancellationToken cancellationToken = default)
    {
        var result = await InvokeAsync<FormatsListResultDto>(new { cmd = "formats_list" }, cancellationToken);
        return result.Formats;
    }

    public async Task<JnovelConfigDto> GetConfigAsync(CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<ConfigGetResultDto>(new { cmd = "config_get" }, cancellationToken);
        return res.Config;
    }

    public Task<ConfigSetResultDto> SaveConfigAsync(
        JnovelConfigDto config,
        CancellationToken cancellationToken = default) =>
        InvokeAsync<ConfigSetResultDto>(new { cmd = "config_set", config }, cancellationToken);

    public async Task<IReadOnlyList<HistoryEntryDto>> GetHistoryAsync(
        int limit = 100,
        CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<HistoryListResultDto>(new { cmd = "history_list", limit }, cancellationToken);
        return res.History;
    }

    public async Task<IReadOnlyList<LogEntryDto>> GetRecentLogsAsync(
        int limit = 200,
        CancellationToken cancellationToken = default)
    {
        var res = await InvokeAsync<LogsRecentResultDto>(new { cmd = "logs_recent", limit }, cancellationToken);
        return res.Logs;
    }

    public async Task<string> StartSmokeTaskAsync(
        ulong steps = 5,
        ulong intervalMs = 150,
        CancellationToken cancellationToken = default)
    {
        var result = await InvokeAsync<SmokeTaskResultDto>(
            new { cmd = "smoke_task", steps, interval_ms = intervalMs },
            cancellationToken);
        return result.TaskId;
    }

    private Task<T> InvokeAsync<T>(object request, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.Run(() => InvokeSync<T>(request), cancellationToken);
    }

    private unsafe T InvokeSync<T>(object request)
    {
        ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);

        var addedRef = false;
        try
        {
            _handle.DangerousAddRef(ref addedRef);
            var payload = JsonSerializer.Serialize(request, JsonOptions);
            var utf8 = Encoding.UTF8.GetBytes(payload + "\0");
            byte* respPtr;
            fixed (byte* pReq = utf8)
            {
                respPtr = NativeMethods.jnovel_invoke_json(_handle.AsPointer(), pReq);
            }

            if (respPtr is null)
            {
                throw new InvalidOperationException("Native engine returned a null response pointer.");
            }

            string respJson;
            try
            {
                respJson = Marshal.PtrToStringUTF8((IntPtr)respPtr)
                    ?? throw new InvalidOperationException("Native engine returned invalid UTF-8 response.");
            }
            finally
            {
                NativeMethods.jnovel_string_free(respPtr);
            }

            var envelope = JsonSerializer.Deserialize<EngineResponseDto<T>>(respJson, JsonOptions)
                ?? throw new InvalidOperationException($"Failed to parse native response: {respJson}");
            if (!envelope.Ok)
            {
                var err = envelope.Error;
                throw new InvalidOperationException(
                    $"Jnovel engine error [{err?.Code ?? "unknown"}]: {err?.Message ?? "no details"}");
            }

            return envelope.Data is null
                ? throw new InvalidOperationException($"Native response omitted data for {typeof(T).Name}.")
                : envelope.Data;
        }
        finally
        {
            if (addedRef)
            {
                _handle.DangerousRelease();
            }
        }
    }

    private static unsafe void OnNativeEvent(byte* jsonPtr, void* userData)
    {
        if (jsonPtr is null || userData is null)
        {
            return;
        }

        try
        {
            var handle = GCHandle.FromIntPtr((IntPtr)userData);
            if (handle.Target is not JnovelNativeEngine self || Volatile.Read(ref self._disposed) != 0)
            {
                return;
            }

            var json = Marshal.PtrToStringUTF8((IntPtr)jsonPtr);
            if (string.IsNullOrEmpty(json))
            {
                return;
            }

            var ev = JsonSerializer.Deserialize<EngineEventDto>(json, JsonOptions);
            if (ev is not null)
            {
                self._events.Writer.TryWrite(ev);
            }
        }
        catch
        {
            // Never propagate managed exceptions back across the C ABI boundary.
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }

        _handle.Dispose();
        _events.Writer.TryComplete();
        if (_selfHandle.IsAllocated)
        {
            _selfHandle.Free();
        }
    }
}
