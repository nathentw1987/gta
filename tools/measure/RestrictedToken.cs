// Starts a command line as a normal (medium integrity, non-administrator)
// process from an elevated shell, so a run started from an elevated shell
// does not give the title admin rights. From an elevated split token it uses
// the unelevated token of the same user's desktop shell (explorer.exe) with
// CreateProcessWithTokenW; from an unelevated shell it duplicates the
// caller's own token. Where no unelevated token exists (built-in Administrator
// or UAC off) it falls back to a restricted copy of the caller's token: the
// Administrators group deny-only, every privilege but SeChangeNotify dropped,
// medium integrity. It never starts anything above medium integrity.
using System;
using System.Runtime.InteropServices;

public static class LarpRestricted
{
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("kernel32.dll")]
    static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32.dll")]
    static extern IntPtr LocalFree(IntPtr mem);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool CreateRestrictedToken(IntPtr token, uint flags, uint disableCount, SidAndAttributes[] disable,
        uint deleteCount, IntPtr delete, uint restrictCount, IntPtr restrict, out IntPtr newToken);
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool CreateProcessAsUser(IntPtr token, string app, string cmd, IntPtr pa, IntPtr ta, bool inherit,
        uint flags, IntPtr env, string dir, ref StartupInfo si, out ProcessInformation pi);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool GetTokenInformation(IntPtr token, int infoClass, IntPtr buffer, int length, out int returned);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool DuplicateTokenEx(IntPtr token, uint access, IntPtr attrs, int impersonationLevel, int tokenType, out IntPtr newToken);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool SetTokenInformation(IntPtr token, int infoClass, ref MandatoryLabel label, int length);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool ConvertStringSidToSid(string sid, out IntPtr psid);
    [DllImport("advapi32.dll")]
    static extern bool EqualSid(IntPtr a, IntPtr b);
    [DllImport("user32.dll")]
    static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
    [DllImport("advapi32.dll")]
    static extern uint GetLengthSid(IntPtr sid);
    [DllImport("advapi32.dll")]
    static extern IntPtr GetSidSubAuthority(IntPtr sid, uint index);
    [DllImport("advapi32.dll")]
    static extern IntPtr GetSidSubAuthorityCount(IntPtr sid);
    [DllImport("userenv.dll", SetLastError = true)]
    static extern bool CreateEnvironmentBlock(out IntPtr env, IntPtr token, bool inherit);
    [DllImport("userenv.dll", SetLastError = true)]
    static extern bool DestroyEnvironmentBlock(IntPtr env);
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool CreateProcessWithTokenW(IntPtr token, uint logonFlags, string app, string cmd, uint flags,
        IntPtr env, string dir, ref StartupInfo si, out ProcessInformation pi);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool CreateProcess(string app, string cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags,
        IntPtr env, string dir, ref StartupInfo si, out ProcessInformation pi);

    [StructLayout(LayoutKind.Sequential)]
    public struct SidAndAttributes { public IntPtr Sid; public uint Attributes; }
    [StructLayout(LayoutKind.Sequential)]
    public struct MandatoryLabel { public SidAndAttributes Label; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct StartupInfo
    {
        public int cb; public string reserved, desktop, title;
        public int x, y, xSize, ySize, xChars, yChars, fill, flags;
        public short show, reserved2; public IntPtr reserved3, stdIn, stdOut, stdErr;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct ProcessInformation { public IntPtr process, thread; public int pid, tid; }

    const uint TOKEN_QUERY = 0x0008;
    const uint TOKEN_DUPLICATE = 0x0002;
    const uint TOKEN_ASSIGN_PRIMARY = 0x0001;
    const uint TOKEN_ALL_ACCESS_FOR_START = 0x0001 | 0x0002 | 0x0008 | 0x0080 | 0x0100;
    const uint MAXIMUM_ALLOWED = 0x02000000;
    const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000;
    const int TokenUser = 1;
    const int TokenElevationType = 18;
    const int TokenIntegrityLevel = 25;
    const int SecurityImpersonation = 2;
    const int TokenPrimary = 1;
    const uint LOGON_WITH_PROFILE = 0x1;
    const uint CREATE_UNICODE_ENVIRONMENT = 0x400;
    const uint CREATE_NEW_CONSOLE = 0x10;
    const int MEDIUM_RID = 0x2000;
    const uint DISABLE_MAX_PRIVILEGE = 0x1;
    const uint SE_GROUP_INTEGRITY = 0x20;

    /// Starts `commandLine` as a medium-integrity process; returns its process id.
    public static int Start(string commandLine)
    {
        IntPtr self;
        if (!OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS_FOR_START, out self))
            throw new Exception("OpenProcessToken failed: " + Marshal.GetLastWin32Error());
        IntPtr primary = IntPtr.Zero, env = IntPtr.Zero;
        try
        {
            if (ElevationType(self) != 2) // not the elevated half of a split token
            {
                if (TokenIntegrity(self) > MEDIUM_RID) return StartRestricted(self, commandLine); // UAC off or built-in Administrator
                var si0 = new StartupInfo();
                si0.cb = Marshal.SizeOf(si0);
                ProcessInformation pi0;
                if (!CreateProcess(null, commandLine, IntPtr.Zero, IntPtr.Zero, false, CREATE_NEW_CONSOLE, IntPtr.Zero, null, ref si0, out pi0))
                    throw new Exception("CreateProcess failed: " + Marshal.GetLastWin32Error());
                CloseHandle(pi0.thread);
                CloseHandle(pi0.process);
                return pi0.pid;
            }
            primary = ShellToken();
            if (primary == IntPtr.Zero) return StartRestricted(self, commandLine);

            if (!CreateEnvironmentBlock(out env, primary, false))
                throw new Exception("CreateEnvironmentBlock failed: " + Marshal.GetLastWin32Error());

            var si = new StartupInfo();
            si.cb = Marshal.SizeOf(si);
            si.desktop = "winsta0\\default";
            ProcessInformation pi;
            if (!CreateProcessWithTokenW(primary, LOGON_WITH_PROFILE, null, commandLine,
                    CREATE_UNICODE_ENVIRONMENT | CREATE_NEW_CONSOLE, env, null, ref si, out pi))
                throw new Exception("CreateProcessWithTokenW failed: " + Marshal.GetLastWin32Error());
            CloseHandle(pi.thread);
            CloseHandle(pi.process);
            return pi.pid;
        }
        finally
        {
            if (env != IntPtr.Zero) DestroyEnvironmentBlock(env);
            if (primary != IntPtr.Zero) CloseHandle(primary);
            CloseHandle(self);
        }
    }

    // The fallback: a restricted copy of the caller's own token, medium integrity.
    static int StartRestricted(IntPtr self, string commandLine)
    {
        IntPtr admins = IntPtr.Zero, medium = IntPtr.Zero, restricted = IntPtr.Zero;
        try
        {
            if (!ConvertStringSidToSid("S-1-5-32-544", out admins))
                throw new Exception("ConvertStringSidToSid failed: " + Marshal.GetLastWin32Error());
            var disable = new[] { new SidAndAttributes { Sid = admins } };
            if (!CreateRestrictedToken(self, DISABLE_MAX_PRIVILEGE, 1, disable, 0, IntPtr.Zero, 0, IntPtr.Zero, out restricted))
                throw new Exception("CreateRestrictedToken failed: " + Marshal.GetLastWin32Error());
            if (!ConvertStringSidToSid("S-1-16-8192", out medium))
                throw new Exception("ConvertStringSidToSid failed: " + Marshal.GetLastWin32Error());
            var label = new MandatoryLabel { Label = new SidAndAttributes { Sid = medium, Attributes = SE_GROUP_INTEGRITY } };
            if (!SetTokenInformation(restricted, TokenIntegrityLevel, ref label, Marshal.SizeOf(label) + (int)GetLengthSid(medium)))
                throw new Exception("SetTokenInformation failed: " + Marshal.GetLastWin32Error());
            var si = new StartupInfo();
            si.cb = Marshal.SizeOf(si);
            ProcessInformation pi;
            if (!CreateProcessAsUser(restricted, null, commandLine, IntPtr.Zero, IntPtr.Zero, false, CREATE_NEW_CONSOLE,
                    IntPtr.Zero, null, ref si, out pi))
                throw new Exception("CreateProcessAsUser failed: " + Marshal.GetLastWin32Error());
            CloseHandle(pi.thread);
            CloseHandle(pi.process);
            return pi.pid;
        }
        finally
        {
            if (restricted != IntPtr.Zero) CloseHandle(restricted);
            if (admins != IntPtr.Zero) LocalFree(admins);
            if (medium != IntPtr.Zero) LocalFree(medium);
        }
    }

    // The unelevated token of the desktop shell (explorer.exe), or IntPtr.Zero when it is not one.
    //  GetTokenInformation(TokenLinkedToken)
    // only returns an identification-level token to a non-SYSTEM caller, which cannot be duplicated
    // into a primary token (DuplicateTokenEx fails with 1346), so the shell's token stands in for it.
    static IntPtr ShellToken()
    {
        IntPtr hwnd = GetShellWindow();
        if (hwnd == IntPtr.Zero) return IntPtr.Zero; // no shell window
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        IntPtr proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if (proc == IntPtr.Zero) throw new Exception("OpenProcess(shell) failed: " + Marshal.GetLastWin32Error());
        IntPtr shell = IntPtr.Zero, self = IntPtr.Zero, primary = IntPtr.Zero;
        try
        {
            if (!OpenProcessToken(proc, TOKEN_QUERY | TOKEN_DUPLICATE, out shell))
                throw new Exception("OpenProcessToken(shell) failed: " + Marshal.GetLastWin32Error());
            if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, out self))
                throw new Exception("OpenProcessToken failed: " + Marshal.GetLastWin32Error());
            // Another user's shell, or an elevated one (built-in Administrator), is no unelevated token of ours.
            if (!SameUser(shell, self) || TokenIntegrity(shell) > MEDIUM_RID) return IntPtr.Zero;
            if (!DuplicateTokenEx(shell, MAXIMUM_ALLOWED, IntPtr.Zero, SecurityImpersonation, TokenPrimary, out primary))
                throw new Exception("DuplicateTokenEx(shell) failed: " + Marshal.GetLastWin32Error());
            return primary;
        }
        finally
        {
            if (shell != IntPtr.Zero) CloseHandle(shell);
            if (self != IntPtr.Zero) CloseHandle(self);
            CloseHandle(proc);
        }
    }

    static bool SameUser(IntPtr a, IntPtr b)
    {
        IntPtr x = Marshal.AllocHGlobal(512), y = Marshal.AllocHGlobal(512);
        try
        {
            int n;
            if (!GetTokenInformation(a, TokenUser, x, 512, out n)) return false;
            if (!GetTokenInformation(b, TokenUser, y, 512, out n)) return false;
            return EqualSid(Marshal.ReadIntPtr(x), Marshal.ReadIntPtr(y));
        }
        finally { Marshal.FreeHGlobal(x); Marshal.FreeHGlobal(y); }
    }

    static int ElevationType(IntPtr token)
    {
        IntPtr buffer = Marshal.AllocHGlobal(4);
        try
        {
            int returned;
            if (!GetTokenInformation(token, TokenElevationType, buffer, 4, out returned)) return 0;
            return Marshal.ReadInt32(buffer);
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }

    static int TokenIntegrity(IntPtr token)
    {
        IntPtr buffer = Marshal.AllocHGlobal(256);
        try
        {
            int returned;
            if (!GetTokenInformation(token, TokenIntegrityLevel, buffer, 256, out returned)) return -1;
            IntPtr sid = Marshal.ReadIntPtr(buffer);
            int count = Marshal.ReadByte(GetSidSubAuthorityCount(sid));
            return Marshal.ReadInt32(GetSidSubAuthority(sid, (uint)(count - 1)));
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }

    /// The integrity level RID of a process (0x2000 medium, 0x3000 high), or -1.
    public static int Integrity(IntPtr process)
    {
        IntPtr token;
        if (!OpenProcessToken(process, TOKEN_QUERY, out token)) return -1;
        try { return TokenIntegrity(token); }
        finally { CloseHandle(token); }
    }
}
