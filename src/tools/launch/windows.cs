using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

// A detached guardian. Check for enclosing jobs before assigning the suspended
// application to a private job that lives until the last descendant exits.
public static partial class JecodeLaunch {
    const uint CreateSuspended = 0x00000004;
    const uint DetachedProcess = 0x00000008;
    const uint NewProcessGroup = 0x00000200;
    const uint StartfUseStdHandles = 0x00000100;
    const uint GenericReadWrite = 0xC0000000;
    const uint OpenExisting = 3;
    const uint WaitObject0 = 0;
    const uint WaitTimeout = 258;
    const uint Infinite = 0xffffffff;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct StartupInfo {
        public int Size;
        public string Reserved;
        public string Desktop;
        public string Title;
        public uint X;
        public uint Y;
        public uint XSize;
        public uint YSize;
        public uint XCountChars;
        public uint YCountChars;
        public uint FillAttribute;
        public uint Flags;
        public short ShowWindow;
        public short Reserved2;
        public IntPtr ReservedBytes;
        public IntPtr StdInput;
        public IntPtr StdOutput;
        public IntPtr StdError;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInformation {
        public IntPtr Process;
        public IntPtr Thread;
        public uint ProcessId;
        public uint ThreadId;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct SecurityAttributes {
        public int Length;
        public IntPtr Descriptor;
        [MarshalAs(UnmanagedType.Bool)] public bool Inherit;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool IsProcessInJob(IntPtr process, IntPtr job, [MarshalAs(UnmanagedType.Bool)] out bool inJob);
    [DllImport("kernel32.dll")]
    static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode, EntryPoint = "CreateProcessW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool CreateProcess(string application, StringBuilder commandLine,
        IntPtr processAttributes, IntPtr threadAttributes, [MarshalAs(UnmanagedType.Bool)] bool inherit,
        uint flags, IntPtr environment, string directory, ref StartupInfo startup, out ProcessInformation process);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool GetExitCodeProcess(IntPtr process, out uint code);
    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool TerminateProcess(IntPtr process, uint code);
    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode, EntryPoint = "CreateFileW")]
    static extern IntPtr CreateFile(string name, uint access, uint share, ref SecurityAttributes attributes,
        uint creation, uint flags, IntPtr template);
    [DllImport("kernel32.dll")]
    static extern IntPtr GetStdHandle(int kind);
    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool SetHandleInformation(IntPtr handle, uint mask, uint flags);

    static int Error() { return Marshal.GetLastWin32Error(); }

    static string ReadString(BinaryReader input) {
        int length = input.ReadInt32();
        if (length < 0 || length > 1000000) throw new InvalidDataException("Invalid launch field length");
        byte[] bytes = input.ReadBytes(checked(length * 2));
        if (bytes.Length != length * 2) throw new EndOfStreamException("Incomplete launch field");
        return Encoding.Unicode.GetString(bytes);
    }

    static void Message(BinaryWriter output, byte kind, uint pid, string detail) {
        output.Write(kind);
        if (kind == 1 || kind == 5) output.Write(pid);
        if (kind == 0 || kind == 4 || kind == 5) {
            byte[] text = Encoding.UTF8.GetBytes(detail);
            output.Write(text.Length);
            output.Write(text);
        }
        output.Flush();
    }

    static bool StopSuspended(IntPtr process) {
        return TerminateProcess(process, 1) && WaitForSingleObject(process, 5000) == WaitObject0;
    }

    // A closed status pipe means the owner ended, not that the launch should.
    static void Report(BinaryWriter output, byte kind, uint pid, string detail) {
        try { Message(output, kind, pid, detail); } catch (IOException) { }
    }

    // A reader checking the record takes a brief whole-file shared lock.
    static void LockRecord(FileStream record) {
        for (int attempt = 0; ; attempt++) {
            try { record.Lock(4096, 1); return; }
            catch (IOException) { if (attempt >= 50) throw; }
            System.Threading.Thread.Sleep(20);
        }
    }

    public static int Main(string[] args) {
        if (args.Length == 3 && args[0] == "--nested-test")
            return NestedFixture(args[1], args[2]);
        return Launch();
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool TerminateJobObject(IntPtr job, uint code);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool QueryInformationJobObject(IntPtr job, int infoClass,
        [Out] long[] info, int length, IntPtr returned);

    static bool Active(IntPtr job) {
        // JOBOBJECT_BASIC_ACCOUNTING_INFORMATION: four LARGE_INTEGERs then
        // page faults, total processes, active processes, terminated processes.
        var info = new long[6];
        if (!QueryInformationJobObject(job, 1, info, 48, IntPtr.Zero))
            throw new IOException("Could not inspect persistent job: " + Error());
        return (uint)info[5] != 0;
    }

    static int Launch() {
        var output = new BinaryWriter(Console.OpenStandardOutput());
        var process = new ProcessInformation();
        IntPtr nul = IntPtr.Zero, job = IntPtr.Zero;
        FileStream record = null;
        long length = 0;
        bool resumed = false, announced = false;
        try {
            bool inJob;
            if (!IsProcessInJob(GetCurrentProcess(), IntPtr.Zero, out inJob))
                throw new IOException("Could not verify host Job Object membership (Windows error " + Error() + ")");
            if (inJob) {
                Message(output, 0, 0, "The host kept the launch helper inside a Job Object; nothing was launched");
                return 1;
            }
            var input = new BinaryReader(Console.OpenStandardInput());
            string program = ReadString(input);
            int count = input.ReadInt32();
            if (count < 0 || count > 100000) throw new InvalidDataException("Invalid argument count");
            var command = new StringBuilder(JecodeWindowsCommand.Quote(program));
            for (int i = 0; i < count; i++) command.Append(' ').Append(JecodeWindowsCommand.Quote(ReadString(input)));
            int waitMs = input.ReadInt32();
            if (waitMs < 0 || waitMs > 60000) throw new InvalidDataException("Invalid observation time");
            string executable = JecodeWindowsCommand.ResolveProgram(program);
            string path = ReadString(input);
            var attributes = new SecurityAttributes();
            attributes.Length = Marshal.SizeOf(typeof(SecurityAttributes));
            IntPtr file = CreateFile(path, GenericReadWrite, 3, ref attributes, OpenExisting, 0, IntPtr.Zero);
            if (file == new IntPtr(-1)) throw new IOException("Could not open launch record: " + Error());
            record = new FileStream(new Microsoft.Win32.SafeHandles.SafeFileHandle(file, true), FileAccess.ReadWrite);
            // Lock beyond the data: readers can inspect the record and append a stop.
            LockRecord(record);
            length = record.Length;
            job = CreateJobObject(IntPtr.Zero, null);
            if (job == IntPtr.Zero) throw new IOException("Could not create persistent job: " + Error());
            var limits = new ExtendedLimitInformation();
            limits.Basic.LimitFlags = JobKillOnClose;
            if (!SetInformationJobObject(job, 9, ref limits, Marshal.SizeOf(typeof(ExtendedLimitInformation))))
                throw new IOException("Could not protect persistent job: " + Error());
            var security = new SecurityAttributes();
            security.Length = Marshal.SizeOf(typeof(SecurityAttributes));
            security.Inherit = true;
            nul = CreateFile("NUL", GenericReadWrite, 3, ref security, OpenExisting, 0, IntPtr.Zero);
            if (nul == new IntPtr(-1)) throw new IOException("Could not open the null device (Windows error " + Error() + ")");
            foreach (int kind in new int[] { -10, -11, -12 }) {
                IntPtr handle = GetStdHandle(kind);
                if (handle != IntPtr.Zero && handle != new IntPtr(-1) && !SetHandleInformation(handle, 1, 0))
                    throw new IOException("Could not isolate the launch helper's pipes (Windows error " + Error() + ")");
            }
            var startup = new StartupInfo();
            startup.Size = Marshal.SizeOf(typeof(StartupInfo));
            startup.Flags = StartfUseStdHandles;
            startup.StdInput = nul;
            startup.StdOutput = nul;
            startup.StdError = nul;
            if (!CreateProcess(executable, command, IntPtr.Zero, IntPtr.Zero, true,
                CreateSuspended | DetachedProcess | NewProcessGroup, IntPtr.Zero, null, ref startup, out process))
                throw new IOException("CreateProcess failed (Windows error " + Error() + ")");
            if (!IsProcessInJob(process.Process, IntPtr.Zero, out inJob) || inJob) {
                string reason = inJob ? "The application remained in a Job Object" :
                    "Could not verify application Job Object membership (Windows error " + Error() + ")";
                if (StopSuspended(process.Process)) {
                    Message(output, 0, 0, reason + "; nothing was launched");
                } else {
                    Message(output, 5, process.ProcessId, reason + "; could not confirm cleanup of the suspended application");
                }
                return 1;
            }
            if (!AssignProcessToJobObject(job, process.Process))
                throw new IOException("Could not assign persistent job: " + Error());
            if (ResumeThread(process.Thread) == Infinite)
                throw new IOException("ResumeThread failed (Windows error " + Error() + ")");
            resumed = true;
            Message(output, 1, process.ProcessId, "");
            announced = true;
            var clock = System.Diagnostics.Stopwatch.StartNew();
            uint wait;
            do {
                if (record.Length != length) break;
                wait = WaitForSingleObject(process.Process, (uint)Math.Min(100, Math.Max(0, waitMs - clock.ElapsedMilliseconds)));
                if (wait != WaitTimeout) break;
            } while (clock.ElapsedMilliseconds < waitMs);
            wait = WaitForSingleObject(process.Process, 0);
            if (wait == WaitTimeout) {
                output.Write((byte)3);
            } else if (wait == WaitObject0) {
                uint code;
                if (!GetExitCodeProcess(process.Process, out code))
                    throw new IOException("GetExitCodeProcess failed (Windows error " + Error() + ")");
                output.Write((byte)2);
                output.Write(unchecked((int)code));
            } else {
                throw new IOException("WaitForSingleObject failed (Windows error " + Error() + ")");
            }
            output.Flush();
            return 0;
        } catch (Exception error) {
            if (process.Process != IntPtr.Zero && !resumed && StopSuspended(process.Process)) {
                Report(output, 0, 0, error.Message + "; nothing was launched");
            } else if (announced) {
                Report(output, 4, 0, error.Message);
            } else if (process.Process != IntPtr.Zero) {
                Report(output, 5, process.ProcessId, error.Message + "; launch outcome is unknown");
            } else {
                Report(output, 0, 0, error.Message + "; nothing was launched");
            }
            return 1;
        } finally {
            // An observation cancellation or closed status pipe is not a stop.
            try {
                if (resumed) {
                    while (Active(job)) {
                        if (record.Length != length && !TerminateJobObject(job, 1))
                            throw new IOException("Could not stop persistent job: " + Error());
                        System.Threading.Thread.Sleep(100);
                    }
                }
            } finally {
                if (job != IntPtr.Zero) CloseHandle(job);
                if (record != null) record.Dispose();
            }
            if (process.Thread != IntPtr.Zero) CloseHandle(process.Thread);
            if (process.Process != IntPtr.Zero) CloseHandle(process.Process);
            if (nul != IntPtr.Zero && nul != new IntPtr(-1)) CloseHandle(nul);
        }
    }
}
