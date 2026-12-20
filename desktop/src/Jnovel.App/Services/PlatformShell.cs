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
        else
        {
            OpenPath(dir);
        }
    }
}
