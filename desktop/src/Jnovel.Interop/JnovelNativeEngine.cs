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

    private unsafe JnovelNativeEngine(EngineConfigDto? config)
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

    public static JnovelNativeEngine Create(EngineConfigDto? config = null) => new(config);

    public Task<PingResultDto> PingAsync(CancellationToken cancellationToken = default) =>
        InvokeAsync<PingResultDto>(new { cmd = "ping" }, cancellationToken);

    public async Task<IReadOnlyList<SourceInfoDto>> GetSourcesAsync(CancellationToken cancellationToken = default)
    {
        var result = await InvokeAsync<SourcesListResultDto>(new { cmd = "sources_list" }, cancellationToken);
        return result.Sources;
    }

    public async Task<IReadOnlyList<ExportFormatInfoDto>> GetFormatsAsync(CancellationToken cancellationToken = default)
    {
        var result = await InvokeAsync<FormatsListResultDto>(new { cmd = "formats_list" }, cancellationToken);
        return result.Formats;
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

        // Destroy the native engine FIRST so Rust shuts down its Tokio runtime and stops
        // firing callbacks before we release the GCHandle.
        _handle.Dispose();
        _events.Writer.TryComplete();
        if (_selfHandle.IsAllocated)
        {
            _selfHandle.Free();
        }
    }
}
