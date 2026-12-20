using Jnovel.Contracts;
using Jnovel.Interop;
using Xunit;

namespace Jnovel.Tests;

public sealed class NativeEngineTests
{
    private static JnovelConfigDto MakeTempConfig()
    {
        var dir = Path.Combine(Path.GetTempPath(), "jnovel_dotnet_test_" + Guid.NewGuid().ToString("N"));
        return new JnovelConfigDto
        {
            DataDir = dir,
            DownloadDir = Path.Combine(dir, "downloads"),
            Scheduler = new SchedulerConfigDto { MaxConcurrentTasks = 3 }
        };
    }

    [Fact]
    public async Task PingSourcesFormatsConfigAndRuleValidation_RoundTripOverFfi()
    {
        var cfg = MakeTempConfig();
        using var engine = JnovelNativeEngine.Create(cfg);

        Assert.Equal(1u, engine.ApiVersion);

        var ping = await engine.PingAsync();
        Assert.True(ping.Pong);
        Assert.Equal("0.1.0", ping.EngineVersion);
        Assert.Equal("2024", ping.RustEdition);
        Assert.Equal(3, ping.MaxConcurrentTasks);

        var sources = await engine.GetSourcesAsync();
        Assert.True(sources.Count >= 2);
        var qimao = Assert.Single(sources, s => s.Id == "qimao-skeleton");
        Assert.False(qimao.Configured);
        Assert.False(qimao.Enabled);
        Assert.True(qimao.Capabilities.BulkArchive);

        var parsed = await engine.ParseInputAsync("https://fanqienovel.com/page/7123456789");
        Assert.Equal("book_url", parsed.Kind);
        Assert.Equal("tomato", parsed.SourceId);
        Assert.Equal("7123456789", parsed.BookId);

        var formats = await engine.GetFormatsAsync();
        Assert.Equal(3, formats.Count);

        var invalid = await engine.ValidateRuleJsonAsync("""{"id":"","name":"","url":"bad"}""");
        Assert.False(invalid.Valid);
        Assert.NotEmpty(invalid.Rules[0].Errors);

        var loadedCfg = await engine.GetConfigAsync();
        await engine.SaveConfigAsync(loadedCfg with { Theme = "dark" });
        var reloadedCfg = await engine.GetConfigAsync();
        Assert.Equal("dark", reloadedCfg.Theme);

        var logs = await engine.GetRecentLogsAsync(20);
        Assert.NotEmpty(logs);

        var lib = await engine.GetLibraryAsync();
        Assert.Empty(lib);

        var history = await engine.GetHistoryAsync(10);
        Assert.Empty(history);
    }

    [Fact]
    public async Task SmokeTask_SupportsPauseResumeAndComplete()
    {
        using var engine = JnovelNativeEngine.Create(MakeTempConfig());
        var taskId = await engine.StartSmokeTaskAsync(steps: 4, intervalMs: 25);
        Assert.True(await engine.PauseTaskAsync(taskId));
        await Task.Delay(60);
        Assert.True(await engine.ResumeTaskAsync(taskId));

        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        var sawStarted = false;
        var sawPaused = false;
        var sawResumed = false;
        var sawCompleted = false;

        await foreach (var ev in engine.Events.ReadAllAsync(cts.Token))
        {
            if (ev.TaskId != taskId)
            {
                continue;
            }
            switch (ev.Kind)
            {
                case "task_started": sawStarted = true; break;
                case "task_paused": sawPaused = true; break;
                case "task_resumed": sawResumed = true; break;
                case "task_completed": sawCompleted = true; goto Done;
            }
        }

    Done:
        Assert.True(sawStarted);
        Assert.True(sawPaused);
        Assert.True(sawResumed);
        Assert.True(sawCompleted);
    }

    [Fact]
    public async Task SmokeTask_CanBeCancelled()
    {
        using var engine = JnovelNativeEngine.Create(MakeTempConfig());
        var taskId = await engine.StartSmokeTaskAsync(steps: 30, intervalMs: 80);
        Assert.True(engine.CancelTask(taskId));

        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        var sawCancelled = false;

        await foreach (var ev in engine.Events.ReadAllAsync(cts.Token))
        {
            if (ev.TaskId == taskId && ev.Kind == "task_cancelled")
            {
                sawCancelled = true;
                break;
            }
        }

        Assert.True(sawCancelled);
    }
}
