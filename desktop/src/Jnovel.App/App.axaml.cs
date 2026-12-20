using Avalonia;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Markup.Xaml;
using Jnovel.App.ViewModels;
using Jnovel.App.Views;
using Jnovel.Interop;

namespace Jnovel.App;

public sealed partial class App : Application
{
    private JnovelNativeEngine? _engine;

    public override void Initialize()
    {
        AvaloniaXamlLoader.Load(this);
    }

    public override void OnFrameworkInitializationCompleted()
    {
        if (ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
        {
            var vm = new MainWindowViewModel();
            try
            {
                _engine = JnovelNativeEngine.Create();
                vm.AttachEngine(_engine);
            }
            catch (Exception ex)
            {
                vm.ReportInitError(ex.Message);
            }

            desktop.MainWindow = new MainWindow
            {
                DataContext = vm
            };

            desktop.Exit += (_, _) =>
            {
                vm.Dispose();
                _engine?.Dispose();
                _engine = null;
            };
        }

        base.OnFrameworkInitializationCompleted();
    }
}
