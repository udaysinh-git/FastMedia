# Empties the memory that Windows keeps of files, so that the next start reads from the disk.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Memory {
    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    struct Privileges { public uint Count; public long Luid; public uint Attributes; }
    [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool LookupPrivilegeValue(string system, string name, out long luid);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool AdjustTokenPrivileges(IntPtr token, bool all, ref Privileges now, int size, IntPtr old, IntPtr length);
    [DllImport("ntdll.dll")] static extern int NtSetSystemInformation(int what, ref int command, int size);
    public static void Forget() {
        IntPtr token;
        OpenProcessToken(GetCurrentProcess(), 0x28, out token);
        var wanted = new Privileges { Count = 1, Attributes = 2 };
        LookupPrivilegeValue(null, "SeProfileSingleProcessPrivilege", out wanted.Luid);
        AdjustTokenPrivileges(token, false, ref wanted, 0, IntPtr.Zero, IntPtr.Zero);
        // SystemMemoryListInformation: empty the working sets, write what has changed, drop the rest.
        foreach (int command in new[] { 2, 3, 4 }) {
            int value = command;
            int status = NtSetSystemInformation(80, ref value, sizeof(int));
            if (status != 0) throw new Exception("command " + command + ": 0x" + status.ToString("x"));
        }
    }
}
'@
$ErrorActionPreference = 'Stop'
[Memory]::Forget()
