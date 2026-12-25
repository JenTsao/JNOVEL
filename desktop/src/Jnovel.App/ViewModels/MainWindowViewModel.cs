using System.Collections.ObjectModel;
using System.IO;
using Avalonia;
using Avalonia.Styling;
using Avalonia.Threading;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Jnovel.App.Services;
using Jnovel.Contracts;

namespace Jnovel.App.ViewModels;

public sealed partial class TaskItemViewModel : ObservableObject
{
    public string TaskId { get; init; } = string.Empty;

    [ObservableProperty]
    private string _label = string.Empty;

    [ObservableProperty]
    private string _state = "queued";

    [ObservableProperty]
    private string _stage = "queued";

    [ObservableProperty]
    private double _percent;

    [ObservableProperty]
    private string _message = string.Empty;

    [ObservableProperty]
    private string? _outputPath;

    [ObservableProperty]
    private string? _error;

    public bool IsActive => State is "running" or "queued" or "paused";
    public bool CanPause => State == "running";
    public bool CanResume => State == "paused";
    public bool HasOutput => !string.IsNullOrWhiteSpace(OutputPath);

    partial void OnStateChanged(string value)
    {
        OnPropertyChanged(nameof(IsActive));
        OnPropertyChanged(nameof(CanPause));
        OnPropertyChanged(nameof(CanResume));
    }

    partial void OnOutputPathChanged(string? value)
    {
        OnPropertyChanged(nameof(HasOutput));
    }
}

public sealed partial class MainWindowViewModel : ObservableObject, IDisposable
{
    private const string RuleTemplateRelativePath = "config/rules/rule-template.json";

    private static string? ResolveRuleTemplatePath()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null)
        {
            var candidate = Path.Combine(dir.FullName, RuleTemplateRelativePath);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = dir.Parent;
        }
        return null;
    }

    private static string TryReadRuleTemplate(out string error)
    {
        var path = ResolveRuleTemplatePath();
        if (path is null)
        {
            error = $"未找到规则模板文件：{RuleTemplateRelativePath}";
            return string.Empty;
        }
        try
        {
            error = string.Empty;
            return File.ReadAllText(path);
        }
        catch (Exception ex)
        {
            error = $"载入规则模板失败：{ex.Message}";
            return string.Empty;
        }
    }

    private IJnovelEngine? _engine;
    private CancellationTokenSource? _eventLoopCts;

    // Navigation & global status
    [ObservableProperty] private string _selectedNav = "search";
    [ObservableProperty] private string _statusBanner = "正在初始化 Rust 核心引擎…";
    [ObservableProperty] private string _engineVersionInfo = string.Empty;
    [ObservableProperty] private bool _isConnected;
    [ObservableProperty] private bool _isBusy;

    // Global smart input bar
    [ObservableProperty] private string _smartInput = string.Empty;
    [ObservableProperty] private string _smartInputHint = "开箱即用：直接输入书名（如 十日终焉 / 西游记）、作者、BookID 或链接回车搜索";
    [ObservableProperty] private string _searchSourcesSummary = "正在加载内置书源…";

    // Search view
    [ObservableProperty] private bool _filterSearchNoise = true;
    [ObservableProperty] private string _searchStatus = "直接输入书名或作者，回车即可搜索";
    [ObservableProperty] private string _searchErrorsText = string.Empty;
    public ObservableCollection<SearchHitDto> SearchHits { get; } = [];

    // Book detail & download config view
    [ObservableProperty] private BookDetailDto? _currentBook;
    [ObservableProperty] private string _currentBookUrl = string.Empty;
    [ObservableProperty] private string _selectedFormat = "epub";
    [ObservableProperty] private string _selectedConversion = "keep";
    [ObservableProperty] private string _selectedTxtEncoding = "utf-8";
    [ObservableProperty] private string _selectedDownloadMode = "resume";
    [ObservableProperty] private string _selectedRangeKind = "all";
    [ObservableProperty] private int _rangeStart = 1;
    [ObservableProperty] private int _rangeEnd = 50;
    [ObservableProperty] private int _latestCount = 20;
    [ObservableProperty] private string _customOutputDir = string.Empty;
    [ObservableProperty] private bool _embedImages = true;
    [ObservableProperty] private bool _archiveExisting = true;
    [ObservableProperty] private string _detailStatus = "请先从搜索结果或智能输入框打开一本书";
    public ObservableCollection<ChapterRefDto> BookChapters { get; } = [];

    // Tasks view
    public ObservableCollection<TaskItemViewModel> Tasks { get; } = [];

    // Library & history view
    [ObservableProperty] private string _libraryStatus = "点击刷新读取本地缓存与历史记录";
    [ObservableProperty] private LibraryBookSummaryDto? _pendingDeleteBook;
    public ObservableCollection<LibraryBookSummaryDto> LibraryBooks { get; } = [];
    public ObservableCollection<LibraryUpdateItemDto> UpdateChecks { get; } = [];
    public ObservableCollection<HistoryEntryDto> HistoryItems { get; } = [];

    // Sources & rule editor view
    [ObservableProperty] private string _ruleEditorJson = TryReadRuleTemplate(out _);
    [ObservableProperty] private string _ruleValidationText = string.Empty;
    [ObservableProperty] private string _tomatoEndpointsText = string.Empty;
    [ObservableProperty] private bool _qimaoEnabled;
    [ObservableProperty] private string _qimaoApiBaseUrl = string.Empty;
    [ObservableProperty] private string _qimaoChapterApiBaseUrl = string.Empty;
    [ObservableProperty] private string _qimaoDecryptKeyHex = string.Empty;
    [ObservableProperty] private bool _qimaoBase64Payload = true;
    [ObservableProperty] private string _sourceWarningsText = string.Empty;
    public ObservableCollection<SourceInfoDto> Sources { get; } = [];
    public ObservableCollection<SourceLatencyResultDto> LatencyResults { get; } = [];

    // Settings & logs view
    [ObservableProperty] private string _cfgTheme = "default";
    [ObservableProperty] private string _cfgDataDir = "./data";
    [ObservableProperty] private string _cfgDownloadDir = "./downloads";
    [ObservableProperty] private string _cfgProxyUrl = string.Empty;
    [ObservableProperty] private bool _cfgAllowPrivateNetwork;
    [ObservableProperty] private int _cfgMaxConcurrentTasks = 2;
    [ObservableProperty] private ulong _cfgTimeoutMs = 15_000;
    [ObservableProperty] private ulong _cfgMinIntervalMs = 200;
    [ObservableProperty] private ulong _cfgMaxIntervalMs = 500;
    [ObservableProperty] private string _cfgDefaultFormat = "epub";
    [ObservableProperty] private string _cfgDefaultConversion = "keep";
    [ObservableProperty] private string _cfgTxtEncoding = "utf-8";
    [ObservableProperty] private float _cfgFirstLineIndent = 2.0f;
    [ObservableProperty] private string _settingsStatus = string.Empty;
    public ObservableCollection<string> Logs { get; } = [];

    public IReadOnlyList<string> FormatOptions { get; } = ["epub", "txt", "chapter_txt", "html_zip"];
    public IReadOnlyList<string> ConversionOptions { get; } = ["keep", "zh-hans", "zh-hant", "zh-tw"];
    public IReadOnlyList<string> EncodingOptions { get; } = ["utf-8", "utf-8-bom", "gb18030", "gbk", "big5"];
    public IReadOnlyList<string> ModeOptions { get; } = ["resume", "full", "failed_only", "range_ignore_history"];
    public IReadOnlyList<string> RangeOptions { get; } = ["all", "range", "latest"];
    public IReadOnlyList<string> ThemeOptions { get; } = ["default", "light", "dark"];

    public bool IsSearchPage => SelectedNav == "search";
    public bool IsDetailPage => SelectedNav == "detail";
    public bool IsTasksPage => SelectedNav == "tasks";
    public bool IsLibraryPage => SelectedNav == "library";
    public bool IsSourcesPage => SelectedNav == "sources";
    public bool IsSettingsPage => SelectedNav == "settings";
    public bool IsRangeCustom => SelectedRangeKind == "range";
    public bool IsRangeLatest => SelectedRangeKind == "latest";
    public bool HasPendingDelete => PendingDeleteBook is not null;

    partial void OnSelectedNavChanged(string value)
    {
        OnPropertyChanged(nameof(IsSearchPage));
        OnPropertyChanged(nameof(IsDetailPage));
        OnPropertyChanged(nameof(IsTasksPage));
        OnPropertyChanged(nameof(IsLibraryPage));
        OnPropertyChanged(nameof(IsSourcesPage));
        OnPropertyChanged(nameof(IsSettingsPage));
    }

    partial void OnSelectedRangeKindChanged(string value)
    {
        OnPropertyChanged(nameof(IsRangeCustom));
        OnPropertyChanged(nameof(IsRangeLatest));
    }

    partial void OnPendingDeleteBookChanged(LibraryBookSummaryDto? value)
    {
        OnPropertyChanged(nameof(HasPendingDelete));
    }

    public void AttachEngine(IJnovelEngine engine)
    {
        _engine = engine;
        _eventLoopCts = new CancellationTokenSource();
        _ = PumpEventsBatchedAsync(engine.Events, _eventLoopCts.Token);
        _ = InitializeAsync();
    }

    public void ReportInitError(string message)
    {
        IsConnected = false;
        StatusBanner = $"Rust 引擎加载失败：{message}";
        AppendLog($"[ERROR] {message}");
    }

    [RelayCommand]
    private void Navigate(string target)
    {
        if (!string.IsNullOrWhiteSpace(target))
        {
            SelectedNav = target;
        }
    }

    [RelayCommand]
    private async Task InitializeAsync()
    {
        if (_engine is null)
        {
            return;
        }

        try
        {
            var ping = await _engine.PingAsync();
            IsConnected = ping.Pong;
            EngineVersionInfo = $"v{ping.EngineVersion} · ABI v{_engine.ApiVersion} · {ping.JsSandbox}";
            StatusBanner = $"已连接 Rust 核心 {EngineVersionInfo}";

            await LoadConfigIntoViewAsync();
            await RefreshSourcesAsync();
            await RefreshLibraryAsync();
            await RefreshTasksAsync();
        }
        catch (Exception ex)
        {
            IsConnected = false;
            StatusBanner = $"引擎通信异常：{ex.Message}";
            AppendLog($"[ERROR] {ex.Message}");
        }
    }

    [RelayCommand]
    private async Task SmartSubmitAsync()
    {
        if (_engine is null || string.IsNullOrWhiteSpace(SmartInput))
        {
            return;
        }

        try
        {
            IsBusy = true;
            var parsed = await _engine.ParseInputAsync(SmartInput.Trim());
            switch (parsed.Kind)
            {
                case "book_url":
                    SmartInputHint = $"已识别直达链接：{parsed.SourceId} / {parsed.BookId}";
                    await OpenBookAsync(parsed.SourceId ?? "tomato", parsed.BookId ?? SmartInput.Trim(), parsed.NormalizedUrl);
                    break;

                case "numeric_id":
                    var targetSource = parsed.CandidateSources?.FirstOrDefault() ?? "tomato";
                    SmartInputHint = $"已识别数字 ID：{parsed.Id}（使用源 {targetSource}）";
                    await OpenBookAsync(targetSource, parsed.Id ?? SmartInput.Trim(), null);
                    break;

                case "short_link":
                    SmartInputHint = $"已识别短链（白名单校验通过）：{parsed.Url}";
                    StatusBanner = "短链识别完成，当前请在详情/搜索中补充真实 BookID。";
                    break;

                default:
                    SelectedNav = "search";
                    await RunSearchAsync(parsed.Text ?? SmartInput.Trim());
                    break;
            }
        }
        catch (Exception ex)
        {
            StatusBanner = $"输入解析失败：{ex.Message}";
            AppendLog($"[ERROR] {ex.Message}");
        }
        finally
        {
            IsBusy = false;
        }
    }

    private async Task RunSearchAsync(string query)
    {
        if (_engine is null || string.IsNullOrWhiteSpace(query))
        {
            return;
        }

        SearchStatus = $"正在聚合搜索 “{query}”…";
        SearchErrorsText = string.Empty;
        SearchHits.Clear();

        var result = await _engine.SearchAsync(query, limit: 40, filterNoise: FilterSearchNoise);
        foreach (var hit in result.Hits)
        {
            SearchHits.Add(hit);
        }

        var readySearchCount = Sources.Count(s => s.Enabled && s.Configured && s.Capabilities.Search);
        SearchStatus = result.Hits.Count > 0
            ? $"找到 {result.Hits.Count} 条结果（按相关度排序）"
            : readySearchCount > 0
                ? "暂无匹配结果，可换个关键词或关闭“过滤低相关噪声”重试"
                : "当前无启用的搜索源（请在“书源规则”中启用番茄小说 / 维基文库或导入规则）";

        if (result.Errors.Count > 0)
        {
            SearchErrorsText = string.Join(" | ", result.Errors.Select(e => $"{e.SourceId}: {e.Error}"));
        }
    }

    [RelayCommand]
    private async Task OpenSearchHitAsync(SearchHitDto? hit)
    {
        if (hit is null)
        {
            return;
        }
        await OpenBookAsync(hit.SourceId, hit.BookId, hit.Url);
    }

    private async Task OpenBookAsync(string sourceId, string bookId, string? url)
    {
        if (_engine is null)
        {
            return;
        }

        SelectedNav = "detail";
        DetailStatus = $"正在读取 {sourceId}:{bookId} 的详情与目录…";
        BookChapters.Clear();
        CurrentBook = null;
        CurrentBookUrl = url ?? string.Empty;

        try
        {
            var detail = await _engine.GetBookDetailAsync(sourceId, bookId, url);
            var toc = await _engine.GetBookTocAsync(sourceId, bookId, url);
            CurrentBook = detail;
            foreach (var ch in toc)
            {
                BookChapters.Add(ch);
            }
            var sourceNote = Sources.FirstOrDefault(s => s.Id == sourceId)?.Note;
            DetailStatus = sourceId == "tomato" && string.IsNullOrWhiteSpace(TomatoEndpointsText) && !string.IsNullOrWhiteSpace(sourceNote)
                ? $"已加载《{detail.Title}》，共 {toc.Count} 章 · 提示：{sourceNote}"
                : $"已加载《{detail.Title}》，共 {toc.Count} 章";
            StatusBanner = DetailStatus;
        }
        catch (Exception ex)
        {
            DetailStatus = $"加载失败：{ex.Message}";
            AppendLog($"[ERROR] 加载书籍详情失败: {ex.Message}");
        }
    }

    [RelayCommand]
    private async Task SubmitCurrentBookDownloadAsync()
    {
        if (_engine is null || CurrentBook is null)
        {
            return;
        }

        var range = SelectedRangeKind switch
        {
            "range" => new DownloadRangeDto { Kind = "range", Start = Math.Max(1, RangeStart), End = Math.Max(RangeStart, RangeEnd) },
            "latest" => new DownloadRangeDto { Kind = "latest", Count = Math.Max(1, LatestCount) },
            _ => new DownloadRangeDto { Kind = "all" }
        };

        try
        {
            var taskId = await _engine.SubmitDownloadTaskAsync(new TaskSubmitRequestDto
            {
                SourceId = CurrentBook.SourceId,
                BookId = CurrentBook.BookId,
                Url = string.IsNullOrWhiteSpace(CurrentBookUrl) ? null : CurrentBookUrl,
                Format = SelectedFormat,
                Conversion = SelectedConversion,
                TxtEncoding = SelectedTxtEncoding,
                OutputDir = string.IsNullOrWhiteSpace(CustomOutputDir) ? null : CustomOutputDir,
                Mode = SelectedDownloadMode,
                Range = range,
                EmbedImages = EmbedImages,
                ArchiveExisting = ArchiveExisting
            });

            Tasks.Insert(0, new TaskItemViewModel
            {
                TaskId = taskId,
                Label = $"下载《{CurrentBook.Title}》",
                State = "queued",
                Stage = "queued",
                Message = "已加入队列"
            });
            SelectedNav = "tasks";
            StatusBanner = $"已创建任务 {taskId}";
        }
        catch (Exception ex)
        {
            DetailStatus = $"提交任务失败：{ex.Message}";
            AppendLog($"[ERROR] {ex.Message}");
        }
    }

    [RelayCommand]
    private async Task RunSmokeTaskAsync()
    {
        if (_engine is null)
        {
            return;
        }
        try
        {
            var taskId = await _engine.StartSmokeTaskAsync(steps: 10, intervalMs: 180);
            Tasks.Insert(0, new TaskItemViewModel
            {
                TaskId = taskId,
                Label = "FFI 异步自检",
                State = "running",
                Stage = "verify",
                Message = "正在运行…"
            });
            AppendLog($"[INFO] 启动异步自检任务 {taskId}");
        }
        catch (Exception ex)
        {
            AppendLog($"[ERROR] {ex.Message}");
        }
    }

    [RelayCommand]
    private async Task PauseTaskAsync(TaskItemViewModel? item)
    {
        if (_engine is null || item is null)
        {
            return;
        }
        await _engine.PauseTaskAsync(item.TaskId);
    }

    [RelayCommand]
    private async Task ResumeTaskAsync(TaskItemViewModel? item)
    {
        if (_engine is null || item is null)
        {
            return;
        }
        await _engine.ResumeTaskAsync(item.TaskId);
    }

    [RelayCommand]
    private void CancelTask(TaskItemViewModel? item)
    {
        if (_engine is null || item is null)
        {
            return;
        }
        _engine.CancelTask(item.TaskId);
    }

    [RelayCommand]
    private void OpenTaskOutput(TaskItemViewModel? item)
    {
        if (item?.OutputPath is not null)
        {
            PlatformShell.OpenPath(item.OutputPath);
        }
    }

    [RelayCommand]
    private void RevealTaskOutput(TaskItemViewModel? item)
    {
        if (item?.OutputPath is not null)
        {
            PlatformShell.RevealInFolder(item.OutputPath);
        }
    }

    [RelayCommand]
    private async Task RefreshTasksAsync()
    {
        if (_engine is null)
        {
            return;
        }
        var list = await _engine.GetTasksAsync();
        foreach (var snap in list)
        {
            var existing = Tasks.FirstOrDefault(t => t.TaskId == snap.TaskId);
            if (existing is null)
            {
                Tasks.Add(new TaskItemViewModel
                {
                    TaskId = snap.TaskId,
                    Label = snap.Label,
                    State = snap.State,
                    Stage = snap.Stage,
                    Percent = snap.Percent,
                    Message = snap.Message,
                    OutputPath = snap.OutputPath,
                    Error = snap.Error
                });
            }
            else
            {
                existing.State = snap.State;
                existing.Stage = snap.Stage;
                existing.Percent = snap.Percent;
                existing.Message = snap.Message;
                existing.OutputPath = snap.OutputPath;
                existing.Error = snap.Error;
            }
        }
    }

    [RelayCommand]
    private async Task RefreshLibraryAsync()
    {
        if (_engine is null)
        {
            return;
        }
        var books = await _engine.GetLibraryAsync();
        LibraryBooks.Clear();
        foreach (var b in books)
        {
            LibraryBooks.Add(b);
        }

        var history = await _engine.GetHistoryAsync(50);
        HistoryItems.Clear();
        foreach (var h in history)
        {
            HistoryItems.Add(h);
        }

        LibraryStatus = $"本地已缓存 {books.Count} 本 · 历史导出记录 {history.Count} 条";
    }

    [RelayCommand]
    private async Task CheckUpdatesAsync()
    {
        if (_engine is null)
        {
            return;
        }
        LibraryStatus = "正在检查远端章节更新…";
        UpdateChecks.Clear();
        var updates = await _engine.CheckLibraryUpdatesAsync();
        foreach (var u in updates)
        {
            UpdateChecks.Add(u);
        }
        var count = updates.Count(u => u.HasUpdate);
        LibraryStatus = $"检查完成：发现 {count} 本有新章节";
    }

    [RelayCommand]
    private async Task ResumeUpdateBookAsync(LibraryBookSummaryDto? book)
    {
        if (_engine is null || book is null)
        {
            return;
        }
        var taskId = await _engine.SubmitDownloadTaskAsync(new TaskSubmitRequestDto
        {
            SourceId = book.SourceId,
            BookId = book.BookId,
            Url = book.BookId.StartsWith("http", StringComparison.OrdinalIgnoreCase) ? book.BookId : null,
            Format = SelectedFormat,
            Conversion = SelectedConversion,
            TxtEncoding = SelectedTxtEncoding,
            Mode = "resume"
        });
        Tasks.Insert(0, new TaskItemViewModel
        {
            TaskId = taskId,
            Label = $"追更《{book.Title}》",
            State = "queued",
            Message = "增量追更已加入队列"
        });
        SelectedNav = "tasks";
    }

    [RelayCommand]
    private void RequestDeleteBook(LibraryBookSummaryDto? book)
    {
        PendingDeleteBook = book;
    }

    [RelayCommand]
    private void CancelDeleteBook()
    {
        PendingDeleteBook = null;
    }

    [RelayCommand]
    private async Task ConfirmDeleteBookAsync()
    {
        if (_engine is null || PendingDeleteBook is null)
        {
            return;
        }
        var target = PendingDeleteBook;
        PendingDeleteBook = null;
        await _engine.DeleteLibraryBookAsync(target.SourceId, target.BookId);
        await RefreshLibraryAsync();
        LibraryStatus = $"已清理缓存：《{target.Title}》";
    }

    [RelayCommand]
    private void OpenLibraryBookOutput(LibraryBookSummaryDto? book)
    {
        if (!string.IsNullOrWhiteSpace(book?.LastExportedPath))
        {
            PlatformShell.RevealInFolder(book.LastExportedPath);
        }
    }

    [RelayCommand]
    private async Task RefreshSourcesAsync()
    {
        if (_engine is null)
        {
            return;
        }
        var res = await _engine.GetSourcesResultAsync();
        Sources.Clear();
        foreach (var src in res.Sources)
        {
            Sources.Add(src);
        }
        var readySearch = Sources
            .Where(s => s.Enabled && s.Configured && s.Capabilities.Search)
            .Select(s =>
            {
                var idx = s.Name.IndexOf('（');
                return idx > 0 ? s.Name[..idx] : s.Name;
            })
            .ToList();
        SearchSourcesSummary = readySearch.Count > 0
            ? $"已就绪搜索源 {readySearch.Count} 个：{string.Join(" · ", readySearch)}"
            : "当前无可用搜索源（请在“书源规则”中启用或导入规则）";
        SourceWarningsText = res.Warnings.Count > 0 ? string.Join(" | ", res.Warnings) : string.Empty;
    }

    [RelayCommand]
    private async Task ToggleSourceEnabledAsync(SourceInfoDto? src)
    {
        if (_engine is null || src is null)
        {
            return;
        }
        await _engine.SetSourceEnabledAsync(src.Id, !src.Enabled);
        await RefreshSourcesAsync();
    }

    [RelayCommand]
    private async Task TestSourceLatencyAsync()
    {
        if (_engine is null)
        {
            return;
        }
        LatencyResults.Clear();
        var results = await _engine.TestSourceLatencyAsync();
        foreach (var r in results)
        {
            LatencyResults.Add(r);
        }
    }

    [RelayCommand]
    private void LoadRuleTemplate()
    {
        RuleEditorJson = TryReadRuleTemplate(out var error);
        RuleValidationText = string.IsNullOrEmpty(error) ? "已载入 Schema v1 规则模板" : error;
    }

    [RelayCommand]
    private async Task ValidateRuleAsync()
    {
        if (_engine is null)
        {
            return;
        }
        try
        {
            var res = await _engine.ValidateRuleJsonAsync(RuleEditorJson);
            if (res.Valid)
            {
                RuleValidationText = $"校验通过：{res.Rules.Count} 条规则合法";
            }
            else
            {
                RuleValidationText = string.Join(" | ", res.Rules
                    .Where(r => !r.Valid)
                    .Select(r => $"{r.Id}: {string.Join("; ", r.Errors)}"));
            }
        }
        catch (Exception ex)
        {
            RuleValidationText = $"校验失败：{ex.Message}";
        }
    }

    [RelayCommand]
    private async Task SaveRuleAsync()
    {
        if (_engine is null)
        {
            return;
        }
        try
        {
            var res = await _engine.SaveRuleJsonAsync(RuleEditorJson);
            RuleValidationText = $"已保存并热加载 {res.SavedFiles.Count} 个规则文件";
            await RefreshSourcesAsync();
        }
        catch (Exception ex)
        {
            RuleValidationText = $"保存失败：{ex.Message}";
        }
    }

    [RelayCommand]
    private async Task SaveSourceConfigAsync()
    {
        await SaveConfigAsync();
        await RefreshSourcesAsync();
    }

    private async Task LoadConfigIntoViewAsync()
    {
        if (_engine is null)
        {
            return;
        }
        var cfg = await _engine.GetConfigAsync();
        CfgTheme = cfg.Theme;
        CfgDataDir = cfg.DataDir;
        CfgDownloadDir = cfg.DownloadDir;
        CfgProxyUrl = cfg.Network.ProxyUrl;
        CfgAllowPrivateNetwork = cfg.Network.AllowPrivateNetwork;
        CfgMaxConcurrentTasks = cfg.Scheduler.MaxConcurrentTasks;
        CfgTimeoutMs = cfg.Network.TimeoutMs;
        CfgMinIntervalMs = cfg.Network.MinIntervalMs;
        CfgMaxIntervalMs = cfg.Network.MaxIntervalMs;
        CfgDefaultFormat = cfg.Export.DefaultFormat;
        CfgDefaultConversion = cfg.Export.ChineseConversion;
        CfgTxtEncoding = cfg.Export.TxtEncoding;
        CfgFirstLineIndent = cfg.Export.FirstLineIndentEm;
        SelectedFormat = cfg.Export.DefaultFormat;
        SelectedConversion = cfg.Export.ChineseConversion;
        SelectedTxtEncoding = cfg.Export.TxtEncoding;
        EmbedImages = cfg.Export.EmbedImages;
        ArchiveExisting = cfg.Export.ArchiveExisting;

        TomatoEndpointsText = string.Join(Environment.NewLine, cfg.Sources.Tomato.ApiEndpoints);
        QimaoEnabled = cfg.Sources.Qimao.Enabled;
        QimaoApiBaseUrl = cfg.Sources.Qimao.ApiBaseUrl;
        QimaoChapterApiBaseUrl = cfg.Sources.Qimao.ChapterApiBaseUrl;
        QimaoDecryptKeyHex = cfg.Sources.Qimao.DecryptKeyHex;
        QimaoBase64Payload = cfg.Sources.Qimao.Base64EncodedPayload;
        ApplyTheme(cfg.Theme);
    }

    [RelayCommand]
    private async Task SaveConfigAsync()
    {
        if (_engine is null)
        {
            return;
        }
        try
        {
            var current = await _engine.GetConfigAsync();
            var endpoints = TomatoEndpointsText
                .Split(['\r', '\n'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
                .ToList();
            var next = current with
            {
                Theme = CfgTheme,
                DataDir = CfgDataDir,
                DownloadDir = CfgDownloadDir,
                Network = current.Network with
                {
                    ProxyUrl = CfgProxyUrl,
                    AllowPrivateNetwork = CfgAllowPrivateNetwork,
                    TimeoutMs = CfgTimeoutMs,
                    MinIntervalMs = CfgMinIntervalMs,
                    MaxIntervalMs = Math.Max(CfgMinIntervalMs, CfgMaxIntervalMs)
                },
                Scheduler = current.Scheduler with
                {
                    MaxConcurrentTasks = Math.Max(1, CfgMaxConcurrentTasks)
                },
                Export = current.Export with
                {
                    DefaultFormat = CfgDefaultFormat,
                    ChineseConversion = CfgDefaultConversion,
                    TxtEncoding = CfgTxtEncoding,
                    FirstLineIndentEm = CfgFirstLineIndent,
                    EmbedImages = EmbedImages,
                    ArchiveExisting = ArchiveExisting
                },
                Sources = current.Sources with
                {
                    Tomato = current.Sources.Tomato with { ApiEndpoints = endpoints },
                    Qimao = current.Sources.Qimao with
                    {
                        Enabled = QimaoEnabled,
                        ApiBaseUrl = QimaoApiBaseUrl,
                        ChapterApiBaseUrl = QimaoChapterApiBaseUrl,
                        DecryptKeyHex = QimaoDecryptKeyHex,
                        Base64EncodedPayload = QimaoBase64Payload
                    }
                }
            };
            await _engine.SaveConfigAsync(next);
            ApplyTheme(CfgTheme);
            SettingsStatus = $"设置已保存 ({DateTime.Now:HH:mm:ss})";
            StatusBanner = SettingsStatus;
        }
        catch (Exception ex)
        {
            SettingsStatus = $"保存失败：{ex.Message}";
            AppendLog($"[ERROR] {ex.Message}");
        }
    }

    [RelayCommand]
    private async Task RefreshLogsAsync()
    {
        if (_engine is null)
        {
            return;
        }
        var logs = await _engine.GetRecentLogsAsync(200);
        Logs.Clear();
        foreach (var l in logs.Reverse())
        {
            Logs.Add($"[{l.Level.ToUpperInvariant()}] {l.Message}");
        }
    }

    private static void ApplyTheme(string theme)
    {
        if (Application.Current is null)
        {
            return;
        }
        Application.Current.RequestedThemeVariant = theme switch
        {
            "light" => ThemeVariant.Light,
            "dark" => ThemeVariant.Dark,
            _ => ThemeVariant.Default
        };
    }

    // Batches native engine events on a 60ms window before touching the Avalonia UI thread.
    private async Task PumpEventsBatchedAsync(System.Threading.Channels.ChannelReader<EngineEventDto> reader, CancellationToken ct)
    {
        var buffer = new List<EngineEventDto>(32);
        try
        {
            while (await reader.WaitToReadAsync(ct))
            {
                while (buffer.Count < 128 && reader.TryRead(out var ev))
                {
                    buffer.Add(ev);
                }
                var batch = buffer.ToArray();
                buffer.Clear();
                Dispatcher.UIThread.Post(() =>
                {
                    foreach (var ev in batch)
                    {
                        ApplyEvent(ev);
                    }
                });
                await Task.Delay(60, ct);
            }
        }
        catch (OperationCanceledException)
        {
            // Normal shutdown.
        }
    }

    private void ApplyEvent(EngineEventDto ev)
    {
        if (ev.Kind == "log")
        {
            AppendLog($"[{ev.Level?.ToUpperInvariant() ?? "LOG"}] {ev.Message}");
            return;
        }

        if (string.IsNullOrEmpty(ev.TaskId))
        {
            return;
        }

        var vm = Tasks.FirstOrDefault(t => t.TaskId == ev.TaskId);
        if (vm is null)
        {
            vm = new TaskItemViewModel { TaskId = ev.TaskId, Label = ev.Label ?? ev.TaskId };
            Tasks.Insert(0, vm);
        }

        switch (ev.Kind)
        {
            case "task_started":
                vm.State = "running";
                vm.Label = ev.Label ?? vm.Label;
                vm.Message = $"开始执行（共 {ev.TotalSteps} 步）";
                AppendLog($"[TASK] 开始: {ev.TaskId} - {vm.Label}");
                break;

            case "task_progress":
                if (vm.State == "queued") vm.State = "running";
                vm.Stage = ev.Stage ?? vm.Stage;
                vm.Percent = ev.Percent ?? vm.Percent;
                vm.Message = $"{ev.Message} ({vm.Percent:0}%)";
                break;

            case "task_paused":
                vm.State = "paused";
                vm.Message = "已暂停";
                break;

            case "task_resumed":
                vm.State = "running";
                vm.Message = "已继续执行";
                break;

            case "task_completed":
                vm.State = "completed";
                vm.Percent = 100;
                vm.OutputPath = ev.OutputPath;
                vm.Message = ev.Summary ?? "已完成";
                AppendLog($"[TASK] 完成: {ev.TaskId} - {vm.Message}");
                _ = RefreshLibraryAsync();
                break;

            case "task_cancelled":
                vm.State = "cancelled";
                vm.Message = $"已取消：{ev.Reason}";
                AppendLog($"[TASK] 已取消: {ev.TaskId}");
                break;

            case "task_failed":
                vm.State = "failed";
                vm.Error = ev.Error;
                vm.Message = $"失败：{ev.Error}";
                AppendLog($"[ERROR] 任务失败 {ev.TaskId}: {ev.Error}");
                break;
        }
    }

    private void AppendLog(string line)
    {
        Logs.Insert(0, $"{DateTime.Now:HH:mm:ss} {line}");
        while (Logs.Count > 250)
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
