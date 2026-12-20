using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;

namespace Jnovel.App.Services;

internal static class PlatformShell
{
    public static void OpenPath(string path)
    {
        if (string.IsNullOrWhiteSpace(path))
        {
            return;
        }

        var full = Path.GetFullPath(path);
        if (RuntimeInformation.IsOSPlatform(OSPlatform.Windows))
        {
            Process.Start(new ProcessStartInfo("explorer.exe", $"\"{full}\"") { UseShellExecute = true });
        }
        else if (RuntimeInformation.IsOSPlatform(OSPlatform.OSX))
        {
            Process.Start(new ProcessStartInfo("open", $"\"{full}\"") { UseShellExecute = false });
        }
        else
        {
            Process.Start(new ProcessStartInfo("xdg-open", $"\"{full}\"") { UseShellExecute = false });
        }
    }

    public static void RevealInFolder(string path)
    {
        if (string.IsNullOrWhiteSpace(path))
        {
            return;
        }

        var full = Path.GetFullPath(path);
        var dir = Directory.Exists(full) ? full : Path.GetDirectoryName(full);
        if (string.IsNullOrWhiteSpace(dir))
        {
            return;
        }

        if (RuntimeInformation.IsOSPlatform(OSPlatform.Windows) && File.Exists(full))
        {
            Process.Start(new ProcessStartInfo("explorer.exe", $"/select,\"{full}\"") { UseShellExecute = true });
        }
        else if (RuntimeInformation.IsOSPlatform(OSPlatform.OSX))
        {
            Process.Start(new ProcessStartInfo("open", $"-R \"{full}\"") { UseShellExecute = false });
        }
        else if (RuntimeInformation.IsOSPlatform(OSPlatform.Linux))
        {
            if (!TryRevealOnLinux(full))
            {
                OpenPath(dir);
            }
        }
        else
        {
            OpenPath(dir);
        }
    }

    private static bool TryRevealOnLinux(string full)
    {
        var fileUri = new Uri(full).AbsoluteUri;
        if (TryStartProcess("dbus-send", $"--session --print-reply --dest=org.freedesktop.FileManager1 /org/freedesktop/FileManager1 org.freedesktop.FileManager1.ShowItems array:string:\"{fileUri}\" string:\"\""))
        {
            return true;
        }
        return TryStartProcess("nautilus", $"--select \"{full}\"");
    }

    private static bool TryStartProcess(string fileName, string arguments)
    {
        try
        {
            using var process = Process.Start(new ProcessStartInfo(fileName, arguments) { UseShellExecute = false });
            if (process is null)
            {
                return false;
            }
            if (!process.WaitForExit(3000))
            {
                return true;
            }
            return process.ExitCode == 0;
        }
        catch
        {
            return false;
        }
    }
}
