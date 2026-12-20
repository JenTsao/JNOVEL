using System.Threading.Channels;

namespace Jnovel.Contracts;

public interface IJnovelEngine : IDisposable
{
    uint ApiVersion { get; }

    ChannelReader<EngineEventDto> Events { get; }

    Task<PingResultDto> PingAsync(CancellationToken cancellationToken = default);

    Task<ParsedInputDto> ParseInputAsync(string raw, CancellationToken cancellationToken = default);

    Task<SearchResultDto> SearchAsync(
        string query,
        int limit = 30,
        bool filterNoise = true,
        string? sourceId = null,
        CancellationToken cancellationToken = default);

    Task<BookDetailDto> GetBookDetailAsync(
        string sourceId,
        string bookId,
        string? url = null,
        CancellationToken cancellationToken = default);

    Task<IReadOnlyList<ChapterRefDto>> GetBookTocAsync(
        string sourceId,
        string bookId,
        string? url = null,
        CancellationToken cancellationToken = default);

    Task<string> SubmitDownloadTaskAsync(
        TaskSubmitRequestDto request,
        CancellationToken cancellationToken = default);

    Task<bool> PauseTaskAsync(string taskId, CancellationToken cancellationToken = default);

    Task<bool> ResumeTaskAsync(string taskId, CancellationToken cancellationToken = default);

    bool CancelTask(string taskId);

    Task<IReadOnlyList<TaskSnapshotDto>> GetTasksAsync(CancellationToken cancellationToken = default);

    Task<IReadOnlyList<LibraryBookSummaryDto>> GetLibraryAsync(CancellationToken cancellationToken = default);

    Task<IReadOnlyList<LibraryUpdateItemDto>> CheckLibraryUpdatesAsync(
        string? sourceId = null,
        string? bookId = null,
        CancellationToken cancellationToken = default);

    Task SetIgnoreUpdatesAsync(
        string sourceId,
        string bookId,
        bool ignore,
        CancellationToken cancellationToken = default);

    Task DeleteLibraryBookAsync(
        string sourceId,
        string bookId,
        CancellationToken cancellationToken = default);

    Task<SourcesListResultDto> GetSourcesResultAsync(CancellationToken cancellationToken = default);

    Task<IReadOnlyList<SourceInfoDto>> GetSourcesAsync(CancellationToken cancellationToken = default);

    Task<IReadOnlyList<SourceLatencyResultDto>> TestSourceLatencyAsync(
        string? sourceId = null,
        CancellationToken cancellationToken = default);

    Task<RuleValidateResultDto> ValidateRuleJsonAsync(
        string rawJson,
        CancellationToken cancellationToken = default);

    Task<RuleSaveResultDto> SaveRuleJsonAsync(
        string rawJson,
        CancellationToken cancellationToken = default);

    Task SetSourceEnabledAsync(
        string sourceId,
        bool enabled,
        CancellationToken cancellationToken = default);

    Task<IReadOnlyList<ExportFormatInfoDto>> GetFormatsAsync(CancellationToken cancellationToken = default);

    Task<JnovelConfigDto> GetConfigAsync(CancellationToken cancellationToken = default);

    Task<ConfigSetResultDto> SaveConfigAsync(
        JnovelConfigDto config,
        CancellationToken cancellationToken = default);

    Task<IReadOnlyList<HistoryEntryDto>> GetHistoryAsync(
        int limit = 100,
        CancellationToken cancellationToken = default);

    Task<IReadOnlyList<LogEntryDto>> GetRecentLogsAsync(
        int limit = 200,
        CancellationToken cancellationToken = default);

    Task<string> StartSmokeTaskAsync(
        ulong steps = 5,
        ulong intervalMs = 150,
        CancellationToken cancellationToken = default);
}
