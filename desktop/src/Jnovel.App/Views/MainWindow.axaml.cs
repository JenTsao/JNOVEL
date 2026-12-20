using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Input.Platform;
using Avalonia.Interactivity;
using Avalonia.Platform.Storage;
using Jnovel.App.ViewModels;

namespace Jnovel.App.Views;

public sealed partial class MainWindow : Window
{
    public MainWindow()
    {
        InitializeComponent();
    }

    private void SmartInputBox_OnKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter && DataContext is MainWindowViewModel vm)
        {
            vm.SmartSubmitCommand.Execute(null);
            e.Handled = true;
        }
    }

    private async void PasteButton_OnClick(object? sender, RoutedEventArgs e)
    {
        if (Clipboard is null)
        {
            return;
        }
        var text = await Clipboard.TryGetTextAsync();
        if (string.IsNullOrEmpty(text))
        {
            return;
        }

        // Preserve cursor selection replacement like a native smart address bar.
        var current = SmartInputBox.Text ?? string.Empty;
        var start = Math.Clamp(Math.Min(SmartInputBox.SelectionStart, SmartInputBox.SelectionEnd), 0, current.Length);
        var end = Math.Clamp(Math.Max(SmartInputBox.SelectionStart, SmartInputBox.SelectionEnd), start, current.Length);
        var replaced = current[..start] + text.Trim() + current[end..];
        SmartInputBox.Text = replaced;
        SmartInputBox.CaretIndex = start + text.Trim().Length;
        SmartInputBox.Focus();
    }

    private async void PickOutputFolder_OnClick(object? sender, RoutedEventArgs e)
    {
        if (DataContext is not MainWindowViewModel vm)
        {
            return;
        }
        var folders = await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions
        {
            Title = "选择电子书输出目录",
            AllowMultiple = false
        });
        var first = folders.FirstOrDefault();
        if (first is not null)
        {
            vm.CustomOutputDir = first.Path.LocalPath;
        }
    }
}
