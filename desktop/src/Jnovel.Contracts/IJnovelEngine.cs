using System.Threading.Channels;

namespace Jnovel.Contracts;

public interface IJnovelEngine : IDisposable
{
    uint ApiVersion { get; }

    ChannelReader<EngineEventDto> Events { get; }

    Task<PingResultDto> PingAsync(CancellationToken cancellationToken = default);

    Task<IReadOnlyList<SourceInfoDto>> GetSourcesAsync(CancellationToken cancellationToken = default);

    Task<IReadOnlyList<ExportFormatInfoDto>> GetFormatsAsync(CancellationToken cancellationToken = default);

    Task<string> StartSmokeTaskAsync(
        ulong steps = 5,
        ulong intervalMs = 150,
        CancellationToken cancellationToken = default);

    bool CancelTask(string taskId);
}
