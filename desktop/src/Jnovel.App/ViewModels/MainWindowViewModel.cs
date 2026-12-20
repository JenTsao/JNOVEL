using System.Collections.ObjectModel;
using Avalonia.Threading;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Jnovel.Contracts;

namespace Jnovel.App.ViewModels;

public sealed partial class MainWindowViewModel : ObservableObject, IDisposable
{
    private IJnovelEngine? _engine;
    private CancellationTokenSource? _eventLoopCts;
    private string? _activeTaskId;

    [ObservableProperty]
    private string _statusTitle = "正在初始化 Rust 引擎…";

    [ObservableProperty]
    private string _statusDetail = string.Empty;

    [ObservableProperty]
    private bool _isConnected;

    [ObservableProperty]
    private bool _isTaskRunning;

    [ObservableProperty]
    private double _progressPercent;

    [ObservableProperty]
    private string _progressText = "暂无运行中任务";

    public ObservableCollection<SourceInfoDto> Sources { get; } = [];

    public ObservableCollection<ExportFormatInfoDto> Formats { get; } = [];

    public ObservableCollection<string> Logs { get; } = [];

    public void AttachEngine(IJnovelEngine engine)
    {
        _engine = engine;
        _eventLoopCts = new CancellationTokenSource();
        _ = PumpEventsAsync(engine.Events, _eventLoopCts.Token);
        _ = RefreshAsync();
    }

    public void ReportInitError(string message)
    {
        IsConnected = false;
        StatusTitle = "Rust 引擎加载失败";
        StatusDetail = message;
        AppendLog($"[ERROR] {message}");
    }

    [RelayCommand]
    private async Task RefreshAsync()
    {
        if (_engine is null)
        {
            return;
        }

        try
        {
            var ping = await _engine.PingAsync();
            var sources = await _engine.GetSourcesAsync();
            var formats = await _engine.GetFormatsAsync();

            IsConnected = ping.Pong;
            StatusTitle = $"已连接 Jnovel Rust 核心 v{ping.EngineVersion} (ABI v{_engine.ApiVersion})";
            StatusDetail = $"Rust {ping.RustEdition} · {ping.Bridge} · JS 沙箱: {ping.JsSandbox}";

            Sources.Clear();
            foreach (var source in sources)
            {
                Sources.Add(source);
            }

            Formats.Clear();
            foreach (var format in formats)
            {
                Formats.Add(format);
            }

            AppendLog($"[INFO] Ping 成功，已发现 {sources.Count} 个书源骨架与 {formats.Count} 种导出格式。");
        }
        catch (Exception ex)
        {
            IsConnected = false;
            StatusTitle = "引擎通信异常";
            StatusDetail = ex.Message;
            AppendLog($"[ERROR] {ex.Message}");
        }
    }

    [RelayCommand]
    private async Task RunSmokeTaskAsync()
    {
        if (_engine is null || IsTaskRunning)
        {
            return;
        }

        try
        {
            ProgressPercent = 0;
            ProgressText = "正在提交异步自检任务…";
            _activeTaskId = await _engine.StartSmokeTaskAsync(steps: 10, intervalMs: 200);
            IsTaskRunning = true;
            AppendLog($"[INFO] 已启动任务 {_activeTaskId}");
        }
        catch (Exception ex)
        {
            IsTaskRunning = false;
            AppendLog($"[ERROR] 启动自检任务失败: {ex.Message}");
        }
    }

    [RelayCommand]
    private void CancelSmokeTask()
    {
        if (_engine is null || string.IsNullOrEmpty(_activeTaskId))
        {
            return;
        }

        var ok = _engine.CancelTask(_activeTaskId);
        AppendLog(ok
            ? $"[INFO] 已发送取消信号到 {_activeTaskId}"
            : $"[WARN] 任务 {_activeTaskId} 当前不在运行列表中");
    }

    private async Task PumpEventsAsync(System.Threading.Channels.ChannelReader<EngineEventDto> reader, CancellationToken ct)
    {
        try
        {
            await foreach (var ev in reader.ReadAllAsync(ct))
            {
                Dispatcher.UIThread.Post(() => ApplyEvent(ev));
            }
        }
        catch (OperationCanceledException)
        {
            // Normal shutdown.
        }
    }

    private void ApplyEvent(EngineEventDto ev)
    {
        switch (ev.Kind)
        {
            case "task_started":
                IsTaskRunning = true;
                ProgressPercent = 0;
                ProgressText = $"{ev.Label}（共 {ev.TotalSteps} 步）";
                AppendLog($"[TASK] 开始: {ev.TaskId} - {ev.Label}");
                break;

            case "task_progress":
                ProgressPercent = ev.Percent ?? 0;
                ProgressText = $"{ev.Message} ({ProgressPercent:0}%)";
                break;

            case "task_completed":
                IsTaskRunning = false;
                _activeTaskId = null;
                ProgressPercent = 100;
                ProgressText = ev.Summary ?? "已完成";
                AppendLog($"[TASK] 完成: {ev.TaskId} - {ev.Summary}");
                break;

            case "task_cancelled":
                IsTaskRunning = false;
                _activeTaskId = null;
                ProgressText = $"已取消：{ev.Reason}";
                AppendLog($"[TASK] 已取消: {ev.TaskId} - {ev.Reason}");
                break;

            case "task_failed":
                IsTaskRunning = false;
                _activeTaskId = null;
                ProgressText = $"失败：{ev.Error}";
                AppendLog($"[ERROR] 任务失败 {ev.TaskId}: {ev.Error}");
                break;

            case "log":
                AppendLog($"[{ev.Level?.ToUpperInvariant() ?? "LOG"}] {ev.Message}");
                break;
        }
    }

    private void AppendLog(string line)
    {
        Logs.Insert(0, $"{DateTime.Now:HH:mm:ss} {line}");
        while (Logs.Count > 200)
        {
            Logs.RemoveAt(Logs.Count - 1);
        }
    }

    public void Dispose()
    {
        _eventLoopCts?.Cancel();
        _eventLoopCts?.Dispose();
        _eventLoopCts = null;
    }
}
