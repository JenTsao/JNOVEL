using Jnovel.Contracts;
using Jnovel.Interop;
using Xunit;

namespace Jnovel.Tests;

public sealed class NativeEngineTests
{
    [Fact]
    public async Task PingSourcesAndFormats_RoundTripOverFfi()
    {
        using var engine = JnovelNativeEngine.Create(new EngineConfigDto
        {
            DataDir = "./test-data",
            DownloadDir = "./test-downloads",
            MaxConcurrentTasks = 3
        });

        Assert.Equal(1u, engine.ApiVersion);

        var ping = await engine.PingAsync();
        Assert.True(ping.Pong);
        Assert.Equal("0.1.0", ping.EngineVersion);
        Assert.Equal("2024", ping.RustEdition);
        Assert.Equal(3, ping.MaxConcurrentTasks);

        var sources = await engine.GetSourcesAsync();
        Assert.Equal(3, sources.Count);
        var qimao = Assert.Single(sources, s => s.Id == "qimao-skeleton");
        Assert.False(qimao.Configured);
        Assert.False(qimao.Enabled);
        Assert.True(qimao.Capabilities.BulkArchive);

        var formats = await engine.GetFormatsAsync();
        Assert.Equal(3, formats.Count);
        Assert.Contains(formats, f => f.Id == "epub");
        Assert.Contains(formats, f => f.Id == "txt");
        Assert.Contains(formats, f => f.Id == "chapter_txt");
    }

    [Fact]
    public async Task SmokeTask_EmitsProgressAndCompletes()
    {
        using var engine = JnovelNativeEngine.Create();
        var taskId = await engine.StartSmokeTaskAsync(steps: 3, intervalMs: 15);

        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        var progressCount = 0;
        var sawStarted = false;
        var sawCompleted = false;

        await foreach (var ev in engine.Events.ReadAllAsync(cts.Token))
        {
            if (ev.TaskId != taskId)
            {
                continue;
            }
            switch (ev.Kind)
            {
                case "task_started":
                    sawStarted = true;
                    break;
                case "task_progress":
                    progressCount++;
                    break;
                case "task_completed":
                    sawCompleted = true;
                    goto Done;
            }
        }

    Done:
        Assert.True(sawStarted);
        Assert.Equal(3, progressCount);
        Assert.True(sawCompleted);
    }

    [Fact]
    public async Task SmokeTask_CanBeCancelled()
    {
        using var engine = JnovelNativeEngine.Create();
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
