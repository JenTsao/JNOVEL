using Jnovel.Interop.Native;
using Microsoft.Win32.SafeHandles;

namespace Jnovel.Interop;

internal sealed unsafe class JnovelEngineHandle : SafeHandleZeroOrMinusOneIsInvalid
{
    public JnovelEngineHandle(JnovelEngine* ptr) : base(ownsHandle: true)
    {
        SetHandle((IntPtr)ptr);
    }

    public JnovelEngine* AsPointer() => (JnovelEngine*)handle;

    protected override bool ReleaseHandle()
    {
        if (handle != IntPtr.Zero)
        {
            NativeMethods.jnovel_engine_destroy((JnovelEngine*)handle);
            handle = IntPtr.Zero;
        }
        return true;
    }
}
