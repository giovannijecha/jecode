using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using Microsoft.Win32.SafeHandles;

// Owned, headless verification host for the documented Windows ConPTY ABI.
public sealed partial class JecodeTestPty : IDisposable {
    [StructLayout(LayoutKind.Sequential)]
    struct Coord { public short X, Y; public Coord(short x, short y) { X = x; Y = y; } }
    [StructLayout(LayoutKind.Sequential)]
    struct Startup {
        public int Size;
        public IntPtr Reserved, Desktop, Title;
        public int X, Y, Width, Height, XChars, YChars, Attribute;
        public uint Flags;
        public short Show, ReservedSize;
        public IntPtr ReservedData, Input, Output, Error;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct Extended { public Startup Startup; public IntPtr Attributes; }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo { public IntPtr Process, Thread; public uint Id, ThreadId; }
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool CreatePipe(out IntPtr read, out IntPtr write, IntPtr security, uint size);
    [DllImport("kernel32.dll")]
    static extern int CreatePseudoConsole(Coord size, IntPtr input, IntPtr output, uint flags, out IntPtr console);
    [DllImport("kernel32.dll")]
    static extern int ResizePseudoConsole(IntPtr console, Coord size);
    [DllImport("kernel32.dll")]
    static extern void ClosePseudoConsole(IntPtr console);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, uint flags, ref IntPtr size);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr attribute, IntPtr value, IntPtr size, IntPtr previous, IntPtr returned);
    [DllImport("kernel32.dll")]
    static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessW(string application, StringBuilder command, IntPtr processSecurity, IntPtr threadSecurity, bool inherit, uint flags, IntPtr environment, string directory, ref Extended startup, out ProcessInfo process);
    [DllImport("kernel32.dll")]
    static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32.dll")]
    static extern uint WaitForSingleObject(IntPtr handle, uint timeout);
    [DllImport("kernel32.dll")]
    static extern bool GetExitCodeProcess(IntPtr handle, out uint code);
    [DllImport("kernel32.dll")]
    static extern bool TerminateProcess(IntPtr handle, uint code);
    [DllImport("kernel32.dll")]
    static extern IntPtr GetStdHandle(int handle);
    [DllImport("kernel32.dll")]
    static extern bool SetStdHandle(int handle, IntPtr value);

    IntPtr console, process;
    uint processId;
    FileStream input, output;
    Thread reader;
    readonly StringBuilder received = new StringBuilder();
    readonly object gate = new object();
    long lastReceived;

    static void Check(bool success) {
        if (!success) throw new IOException("ConPTY fixture error " + Marshal.GetLastWin32Error());
    }
    static void Result(int result) { if (result < 0) Marshal.ThrowExceptionForHR(result); }

    public JecodeTestPty() {
        IntPtr inputRead, inputWrite, outputRead, outputWrite;
        Check(CreatePipe(out inputRead, out inputWrite, IntPtr.Zero, 0));
        Check(CreatePipe(out outputRead, out outputWrite, IntPtr.Zero, 0));
        try {
            Result(CreatePseudoConsole(new Coord(80, 24), inputRead, outputWrite, 0, out console));
            input = new FileStream(new SafeFileHandle(inputWrite, true), FileAccess.Write);
            output = new FileStream(new SafeFileHandle(outputRead, true), FileAccess.Read);
        } finally { CloseHandle(inputRead); CloseHandle(outputWrite); }
        // Read available pipe bytes directly. StreamReader.Read(char[]) may
        // hold a short final repaint until its character buffer fills or EOF.
        reader = new Thread(() => {
            using (output) {
                byte[] bytes = new byte[8192];
                char[] characters = new char[Encoding.UTF8.GetMaxCharCount(bytes.Length)];
                Decoder decoder = Encoding.UTF8.GetDecoder();
                try {
                    int count;
                    while ((count = output.Read(bytes, 0, bytes.Length)) > 0) {
                        int length = decoder.GetChars(bytes, 0, count, characters, 0, false);
                        lock (gate) {
                            received.Append(characters, 0, length);
                            if (received.Length > 4 * 1024 * 1024) throw new IOException("ConPTY output exceeded fixture limit");
                            lastReceived = System.Diagnostics.Stopwatch.GetTimestamp();
                            Monitor.PulseAll(gate);
                        }
                    }
                    int tail = decoder.GetChars(new byte[0], 0, 0, characters, 0, true);
                    if (tail > 0) {
                        lock (gate) {
                            received.Append(characters, 0, tail);
                            if (received.Length > 4 * 1024 * 1024) throw new IOException("ConPTY output exceeded fixture limit");
                            Monitor.PulseAll(gate);
                        }
                    }
                } catch (IOException) { }
            }
        });
        reader.IsBackground = true;
        reader.Start();
    }

    public void Start(string executable, string directory, string scenario, string launcher = null) {
        Environment.SetEnvironmentVariable("JECODE_NATIVE_DIR", directory);
        Environment.SetEnvironmentVariable("JECODE_NATIVE_CASE", scenario);
        if (scenario.StartsWith("startup-") || scenario == "npm-launcher") {
            Environment.SetEnvironmentVariable("JECODE_HOME", directory);
            Environment.SetEnvironmentVariable("OPENROUTER_API_KEY", null);
            Environment.SetEnvironmentVariable("OPENROUTER_MODEL", null);
        }
        IntPtr bytes = IntPtr.Zero;
        InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref bytes);
        IntPtr attributes = Marshal.AllocHGlobal(bytes);
        bool initialized = false;
        try {
            Check(InitializeProcThreadAttributeList(attributes, 1, 0, ref bytes));
            initialized = true;
            Check(UpdateProcThreadAttribute(attributes, 0, new IntPtr(0x20016), console, new IntPtr(IntPtr.Size), IntPtr.Zero, IntPtr.Zero));
            var startup = new Extended();
            startup.Startup.Size = Marshal.SizeOf(typeof(Extended));
            startup.Attributes = attributes;
            var command = new StringBuilder(scenario == "npm-launcher"
                ? "\"" + executable + "\" \"" + launcher + "\""
                : "\"" + executable + "\" --exact tui::terminal::windows::native_tests::native_console_fixture --ignored --nocapture --test-threads=1");
            ProcessInfo child;
            // A redirected test runner has pipe-valued standard handles. Leave
            // them empty only while creating the client so ConPTY supplies its
            // own console handles. The host's reader uses independent streams.
            IntPtr savedInput = GetStdHandle(-10), savedOutput = GetStdHandle(-11), savedError = GetStdHandle(-12);
            try {
                Check(SetStdHandle(-10, IntPtr.Zero)); Check(SetStdHandle(-11, IntPtr.Zero)); Check(SetStdHandle(-12, IntPtr.Zero));
                Check(CreateProcessW(executable, command, IntPtr.Zero, IntPtr.Zero, false, 0x80000, IntPtr.Zero, directory, ref startup, out child));
            } finally {
                SetStdHandle(-10, savedInput); SetStdHandle(-11, savedOutput); SetStdHandle(-12, savedError);
            }
            process = child.Process;
            processId = child.Id;
            CloseHandle(child.Thread);
        } finally {
            if (initialized) DeleteProcThreadAttributeList(attributes);
            Marshal.FreeHGlobal(attributes);
        }
    }

    public void Send(string text) {
        byte[] bytes = Encoding.UTF8.GetBytes(text);
        input.Write(bytes, 0, bytes.Length); input.Flush();
    }
    public int Mark() { lock (gate) { return received.Length; } }
    void EnsureVt(string text, string label) {
        lock (gate) {
            if (!received.ToString().Contains(text)) throw new IOException("ConPTY missing " + label + ": " + text);
        }
    }
    public void Wait(string text, int after = 0) { WaitFast(text, after); }

    // Reader wakeups locate the first matching VT bytes without a 10 ms
    // polling floor. This observes the stream, not terminal pixels or keys.
    public void WaitFast(string text, int after = 0) {
        WaitPlain(plain => plain.Contains(text), text, after);
    }

    // ConPTY can restore the title immediately before the first shell line.
    // Neither OSC titles nor CSI controls occupy columns. Keep actual spaces.
    static string PlainText(string stream) {
        return System.Text.RegularExpressions.Regex.Replace(
            stream, TitlePattern + "|\x1b\\[[0-?]*[ -/]*[@-~]", "");
    }

    void WaitPlain(Func<string, bool> shows, string label, int after) {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        lock (gate) {
            while (clock.ElapsedMilliseconds < 20000) {
                string plain = PlainText(received.ToString(after, received.Length - after));
                if (shows(plain)) return;
                long remaining = 20000 - clock.ElapsedMilliseconds;
                if (remaining <= 0) break;
                Monitor.Wait(gate, (int)remaining);
            }
            int length = Math.Min(received.Length, 2000);
            throw new IOException("ConPTY did not show " + label + ": " + received.ToString(received.Length - length, length));
        }
    }

    public void WaitRaw(string text, int after = 0) {
        var clock = System.Diagnostics.Stopwatch.StartNew();
        lock (gate) {
            while (clock.ElapsedMilliseconds < 20000) {
                if (received.ToString(after, received.Length - after).Contains(text)) return;
                Monitor.Wait(gate, 20);
            }
            int length = Math.Min(received.Length, 2000);
            throw new IOException("ConPTY did not emit " + text + ": " +
                received.ToString(received.Length - length, length).Replace("\x1b", "[ESC]"));
        }
    }

    public void EnsureNoRaw(string text, int after) {
        lock (gate) {
            if (received.ToString(after, received.Length - after).Contains(text))
                throw new IOException("ConPTY unexpectedly emitted " + text);
        }
    }

    void EnsureNoText(string text, int after) {
        lock (gate) {
            string plain = PlainText(received.ToString(after, received.Length - after));
            int found = plain.IndexOf(text, StringComparison.Ordinal);
            if (found >= 0) {
                if (text != "[ESC]") throw new IOException("ConPTY unexpectedly showed " + text);
                int start = Math.Max(0, found - 100), end = Math.Min(plain.Length, found + 160);
                throw new IOException("ConPTY unexpectedly showed [ESC] near: " +
                    plain.Substring(start, end - start).Replace("\r", " ").Replace("\n", " "));
            }
        }
    }


    static void PrintLatency(string phase, string kind, double[] samples) {
        double[] sorted = (double[])samples.Clone();
        Array.Sort(sorted);
        var culture = System.Globalization.CultureInfo.InvariantCulture;
        string name = "NATIVE_LATENCY_" + phase + "_" + kind;
        Console.WriteLine(name + "_US=" + string.Join(",", Array.ConvertAll(samples, value => value.ToString("F3", culture))));
        Console.WriteLine(name + "_P50_US=" + sorted[49].ToString("F3", culture));
        Console.WriteLine(name + "_P95_US=" + sorted[94].ToString("F3", culture));
    }

    void MenuLatency(string scenario) {
        WaitFast(scenario == "menu-resumed" ? "FINAL-ANSWER-MARK" : "Write a message");
        double[] open = new double[100], close = new double[100];
        double unit = System.Diagnostics.Stopwatch.Frequency / 1000000.0;
        for (int index = -5; index < open.Length; index++) {
            int start = Mark();
            long sent = System.Diagnostics.Stopwatch.GetTimestamp();
            Send("\x07"); // Ctrl+G
            WaitFast("Commands", start);
            long seen = System.Diagnostics.Stopwatch.GetTimestamp();
            if (index >= 0) open[index] = (seen - sent) / unit;
            start = Mark();
            sent = System.Diagnostics.Stopwatch.GetTimestamp();
            Send("\x1b");
            WaitFast("Write a message", start);
            seen = System.Diagnostics.Stopwatch.GetTimestamp();
            if (index >= 0) close[index] = (seen - sent) / unit;
        }
        PrintLatency(scenario, "OPEN", open);
        PrintLatency(scenario, "CLOSE", close);
        Send("\x11");
        WaitFast("NATIVE_LATENCY_RESTORED");
        Finish(true);
    }

    void Latency() {
        WaitFast("Write a message");
        string phase = "idle";
        double[] burst = new double[100], key = new double[100];
        for (int index = 0; index < burst.Length; index++) {
            string marker = "q" + index.ToString("D3");
            int start = Mark();
            long sent = System.Diagnostics.Stopwatch.GetTimestamp();
            Send(marker);
            WaitFast(marker, start);
            long seen = System.Diagnostics.Stopwatch.GetTimestamp();
            burst[index] = (seen - sent) * 1000000.0 / System.Diagnostics.Stopwatch.Frequency;
            int keyStart = Mark();
            sent = System.Diagnostics.Stopwatch.GetTimestamp();
            Send("!");
            WaitFast("!", keyStart);
            seen = System.Diagnostics.Stopwatch.GetTimestamp();
            key[index] = (seen - sent) * 1000000.0 / System.Diagnostics.Stopwatch.Frequency;
            int clear = Mark();
            Send("\x15");
            WaitFast("Write a message", clear);
        }
        PrintLatency(phase, "BURST4", burst);
        PrintLatency(phase, "KEY", key);
        using (var child = System.Diagnostics.Process.GetProcessById((int)processId)) {
            child.Refresh();
            Console.WriteLine("NATIVE_LATENCY_" + phase + "_CHILD_RUST_WORKING_SET_BYTES=" + child.WorkingSet64);
            Console.WriteLine("NATIVE_LATENCY_" + phase + "_CHILD_RUST_PRIVATE_BYTES=" + child.PrivateMemorySize64);
            Console.WriteLine("NATIVE_LATENCY_" + phase + "_CHILD_RUST_PEAK_RSS_BYTES=" + child.PeakWorkingSet64);
        }
        Send("\x11");
        WaitFast("NATIVE_LATENCY_RESTORED");
        Finish(true);
    }
    public void Resize(short width, short height) { Result(ResizePseudoConsole(console, new Coord(width, height))); Thread.Sleep(200); }
    public void Kill() { Check(TerminateProcess(process, 17)); Finish(false); }
    public void Finish(bool success) {
        if (WaitForSingleObject(process, 20000) != 0) throw new IOException("ConPTY child did not exit");
        uint code; Check(GetExitCodeProcess(process, out code));
        if (success && code != 0) {
            lock (gate) { throw new IOException("ConPTY child exited " + code + ": " + received); }
        }
        CloseHandle(process); process = IntPtr.Zero;
    }

    public static void Run(string executable, string directory, string scenario) {
        using (var pty = new JecodeTestPty()) {
            pty.Start(executable, directory, scenario);
            if (scenario == "startup-setup-fresh") {
                pty.Wait("Providers:"); pty.Send("1\r");
                pty.Wait("OpenRouter API key (hidden):");
                pty.Send("/cancel\r"); pty.Wait("NATIVE_STARTUP_RESTORED"); pty.Finish(true);
            } else if (scenario == "startup-setup-empty") {
                pty.Wait("Providers:"); pty.Send("1\r");
                pty.Wait("OpenRouter API key (hidden):");
                pty.EnsureNoText("Enter keeps the saved key", 0); pty.Send("/cancel\r");
                pty.Wait("NATIVE_STARTUP_RESTORED"); pty.Finish(true);
            } else if (scenario == "startup-splash") {
                pty.Splash();
            } else if (scenario == "startup-fresh" || scenario == "startup-unconfigured-prompt") {
                pty.Wait("1/5");
                pty.Send("\r"); pty.Wait("2/5");
                pty.Send("invalid fixture key\r");
                Thread.Sleep(150);
                pty.EnsureNoText("invalid fixture", 0);
                int back = pty.Mark(); pty.Send("\x1b"); pty.Wait("1/5", back);
                pty.Send("\x1b"); pty.Wait("Setup incomplete");
                int again = pty.Mark(); pty.Send("\r"); pty.Wait("1/5", again);
                pty.Send("\x11"); pty.Wait("NATIVE_STARTUP_RESTORED");
                pty.EnsureNoText("jecode resume ", 0);
                pty.EnsureNoText("jecode closed", 0);
                pty.Finish(true);
            } else if (scenario.StartsWith("startup-")) {
                pty.Wait("Write a message");
                pty.Wait(scenario.StartsWith("startup-fallback") ? "Default provider unavailable" : "No configured provider");
                pty.EnsureVt("JECODE_WARNING_FOREGROUND", "warning foreground");
                // A menu can repaint after only the first fragment. End flushes
                // buffered console text before Enter without changing the draft.
                int next = pty.Mark(); pty.Send("/");
                pty.Wait("Commands", next); pty.Send("new\x1b[F");
                pty.Wait("Start a new conversation", next);
                next = pty.Mark(); pty.Send("\r");
                string result = scenario == "startup-fallback-new" ? "current model kept"
                    : scenario == "startup-fallback" ? "Choose a model" : "No configured provider";
                pty.Wait(result, next);
                pty.EnsureNoText("has no configured account", next);
                int settings = pty.Mark(); pty.Send("/settings\x1b[F");
                pty.Wait("Change saved defaults", settings);
                settings = pty.Mark(); pty.Send("\r");
                pty.Wait("Providers", settings);
                pty.Send("\x1b"); Thread.Sleep(150); pty.Send("\x11");
                pty.Wait("NATIVE_STARTUP_RESTORED");
                pty.Finish(true);
            } else if (scenario.StartsWith("setup-")) {
                pty.Wait("SETUP_SIGN_IN_WAITING");
                if (scenario == "setup-cancel") pty.Send("\r");
                pty.Wait("SETUP_NEXT_PROMPT: ");
                pty.Send("next\r");
                pty.Wait("SETUP_NATIVE_DONE");
                pty.Finish(true);
            } else if (scenario == "split-paste") {
                pty.WaitFast("Write a message");
                int start = pty.Mark();
                // Split both delimiters across console reads. Keep the payload
                // open across the bulk reader's idle flush before ending it.
                pty.Send("\x1b"); Thread.Sleep(30); pty.Send("[200~alpha");
                Thread.Sleep(230);
                pty.Send("\x1b"); Thread.Sleep(5); pty.Send("[201~");
                pty.WaitFast("alpha", start);
                pty.EnsureNoText("[200~", start);
                pty.EnsureNoText("1~", start);
                pty.Send("\x11");
                pty.WaitFast("NATIVE_LATENCY_RESTORED");
                pty.Finish(true);
            } else if (scenario == "menu-fresh" || scenario == "menu-resumed") {
                pty.MenuLatency(scenario);
            } else if (scenario == "latency-idle") {
                pty.Latency();
            } else if (scenario == "idle-collaboration") {
                pty.Wait("held composer draft");
                Thread.Sleep(1200); // No startup or save deadline when the report arrives.
                File.WriteAllText(Path.Combine(directory, "release-idle"), "release");
                pty.Wait("Reviewed the idle return."); // No key after releasing the child.
                int panel = pty.Mark(); pty.Send("\x07");
                pty.Wait("Commands", panel);
                File.WriteAllText(Path.Combine(directory, "release-panel"), "release");
                if (!SpinWait.SpinUntil(() => File.Exists(Path.Combine(directory, "panel-returned")), 5000))
                    throw new IOException("No committed panel return");
                Thread.Sleep(400);
                pty.EnsureNoText("Reviewed after panel close.", panel);
                pty.Send("\x1b");
                pty.Wait("Reviewed after panel close.", panel); // No key after closing the sheet.
                Thread.Sleep(150);
                pty.Send("\x11");
                pty.Wait("NATIVE_IDLE_RESTORED");
                pty.Finish(true);
            } else if (scenario == "idle-dispatch") {
                pty.Wait("Write a message");
                pty.Send("Test queued work"); Thread.Sleep(150); pty.Send("\r");
                pty.Wait("Native queued turn.");
                pty.Send("/export"); Thread.Sleep(150); pty.Send("\r");
                pty.Wait("Queued · /export");
                pty.Send("held composer draft");
                pty.Wait("held composer draft");
                int panel = pty.Mark(); pty.Send("\x07");
                pty.Wait("Commands", panel);
                File.WriteAllText(Path.Combine(directory, "release-turn"), "release");
                if (!SpinWait.SpinUntil(() => File.Exists(Path.Combine(directory, "turn-ready")), 5000))
                    throw new IOException("Turn did not finish with queued work held by the panel");
                Thread.Sleep(400);
                pty.EnsureNoText("Saved JECODE-SESSION", panel);
                pty.Send("\x1b");
                pty.Wait("Saved JECODE-SESSION", panel);
                pty.Send("\x11");
                pty.Wait("NATIVE_IDLE_RESTORED");
                pty.Finish(true);
            } else if (scenario == "idle-autosave") {
                pty.Wait("Write a message");
                // The startup probe must not provide the redraw that saves this draft.
                Thread.Sleep(1200);
                pty.Send("durable idle draft");
                pty.Wait("durable idle draft");
                if (!SpinWait.SpinUntil(() => File.Exists(Path.Combine(directory, "draft-saved")), 5000))
                    throw new IOException("Draft not journaled with no further terminal input");
                pty.Send("\x11");
                pty.Wait("NATIVE_IDLE_RESTORED");
                pty.Finish(true);
            } else if (scenario == "active-long-history") {
                pty.Wait("Write a message");
                pty.Send("inspect long history"); Thread.Sleep(150); pty.Send("\r");
                pty.Wait("NATIVE_STREAM_HEAD");
                int typed = pty.Mark(); pty.Send("kept draft");
                pty.Wait("kept draft", typed);
                int narrow = pty.Mark(); pty.Resize(44, 12);
                pty.Wait("kept draft", narrow);
                pty.Resize(80, 24);
                int stopped = pty.Mark(); pty.Send("\x1b");
                pty.Wait("Stopped", stopped);
                pty.Send("\x11");
                pty.Wait("NATIVE_ACTIVE_HISTORY_RESTORED");
                pty.Finish(true);
            } else if (scenario == "direct-input" || scenario == "stop-terminal") {
                pty.TerminalProcess(directory, scenario == "stop-terminal");
            } else if (scenario == "background-light") {
                pty.WaitRaw("JECODE_LIGHT_BODY");
                pty.Wait("NATIVE_LIGHT_FRAME");
                pty.EnsureNoRaw("48;2;", 0);
                pty.Wait("NATIVE_BACKGROUND_RESTORED");
                pty.Finish(true);
            } else if (scenario == "background-native") {
                pty.WaitFast("Write a message");
                int reported = pty.Mark();
                pty.WaitRaw("JECODE_LIGHT_PLACEHOLDER", reported);
                pty.Send("\x11");
                pty.Wait("NATIVE_BACKGROUND_DETECTED_RESTORED");
                pty.Finish(true);
            } else if (scenario == "modes") {
                pty.Modes();
            } else if (scenario == "auth-panels") {
                pty.Wait("NATIVE_AUTH_PANELS_VERIFIED");
                pty.Finish(true);
            } else if (scenario == "process-panels") {
                pty.Wait("NATIVE_SHELL_SENTINEL");
                pty.Resize(44, 30);
                pty.Wait("PROCESS_NATIVE_44_VERIFIED");
                pty.Resize(80, 30);
                pty.Wait("PROCESS_NATIVE_80_VERIFIED");
                pty.Resize(100, 30);
                pty.Wait("PROCESS_NATIVE_100_VERIFIED");
                pty.Wait("NATIVE_PROCESS_PANELS_RESTORED");
                pty.Finish(true);
            } else if (scenario == "reference-sheets") {
                pty.Wait("NATIVE_SHELL_SENTINEL");
                pty.Resize(44, 30);
                pty.Wait("REFERENCES_NATIVE_44_VERIFIED");
                pty.Resize(80, 30);
                pty.Wait("REFERENCES_NATIVE_80_VERIFIED");
                pty.Resize(100, 30);
                pty.Wait("REFERENCES_NATIVE_100_VERIFIED");
                pty.Wait("NATIVE_REFERENCES_RESTORED");
                pty.Finish(true);
            } else if (scenario == "interactive") {
                // Each renderer phase completes before the TUI startup wait begins.
                pty.Wait("NATIVE_FULL_WIDTH_VERIFIED");
                pty.Wait("NATIVE_TRACE_VERIFIED");
                pty.Wait("NATIVE_ACTIVITY_VERIFIED");
                pty.Wait("NATIVE_AGENTS_VERIFIED");
                pty.Wait("NATIVE_WORK_TOOLS_VERIFIED");
                pty.Wait("Write a message");
                pty.Send("native prompt α🙂"); Thread.Sleep(150); pty.Send("\r");
                pty.Wait("Native row 099");
                pty.WaitPlain(text => System.Text.RegularExpressions.Regex.IsMatch(
                    text, @"Native row 099\s+\d+\.\ds"), "turn duration", 0);
                int trace = pty.Mark(); pty.Send("\x1b[1;3H");
                pty.Wait("↳ read drop me.txt", trace);
                pty.Wait("write native-tool.txt", trace);
                pty.EnsureNoText("native detail", trace);
                pty.Send("\x1b[1;3F");
                // Effort starts on the current choice. Keep the focus as the sheet shrinks.
                pty.Send("/effort"); Thread.Sleep(150);
                int effort = pty.Mark(); pty.Send("\r");
                pty.Wait("Effort · fixture/model", effort);
                // ConPTY emits bold for the focused option, not its visible neighbors.
                pty.WaitRaw("\x1b[1mdefault", effort);
                pty.Wait("current", effort);
                pty.EnsureNoText(">_ Done", effort);
                int moved = pty.Mark(); pty.Send("\x1b[B"); pty.WaitRaw("\x1b[1mlow", moved);
                int narrow = pty.Mark(); pty.Resize(40, 12); pty.Send("\x1b[B"); pty.WaitRaw("\x1b[1mmedium", narrow);
                int shortened = pty.Mark(); pty.Resize(44, 6); pty.Send("\x1b[B"); pty.WaitRaw("\x1b[1mhigh", shortened);
                // Esc closes quietly; the draft below only reaches an open composer.
                pty.Send("\x1b"); Thread.Sleep(150);
                pty.Resize(80, 24);
                pty.Send("kept draft β🙂"); Thread.Sleep(150);
                // Windows Terminal delivers a file drop as a paste of its quoted path.
                pty.Send("\x1b[200~\"" + System.IO.Path.Combine(directory, "drop me.txt") + "\"\x1b[201~");
                pty.Wait("Attached 1 item");
                pty.Wait("kept draft β🙂 drop me.txt ", effort);
                pty.Send("\x1b[<64;10;5M"); pty.Wait("Alt+End latest");
                pty.Send("\x1b[1;3F"); Thread.Sleep(150);
                int page = pty.Mark(); pty.Send("\x1b[5~");
                pty.Wait("Alt+End latest", page);
                int latest = pty.Mark(); pty.Send("\x1b[6~");
                pty.Wait("Native row 099", latest);
                int draftKept = pty.Mark();
                pty.Send("\x1b[A"); Thread.Sleep(100); pty.Send("\x1b[B");
                pty.Resize(40, 12); pty.Resize(5, 2); pty.Resize(80, 24);
                pty.Wait("kept draft", draftKept);
                pty.Send("\x11");
                pty.WaitPlain(text => System.Text.RegularExpressions.Regex.IsMatch(
                    text, @"(?m)^jecode resume [A-Z0-9]{6}\r?$"), "unindented resume command", draftKept);
                pty.EnsureNoText("jecode closed", draftKept);
                pty.Wait("NATIVE_RESTORED");
                pty.Finish(true);
            } else if (scenario == "input-recovery") {
                pty.Wait("NATIVE_INPUT_RECOVERY_RESTORED");
                pty.Finish(true);
            } else if (scenario == "delete-current") {
                pty.Wait("Write a message");
                pty.Send("/resume"); Thread.Sleep(150); pty.Send("\r");
                pty.Wait("No saved conversations");
                int initiallyEmpty = pty.Mark(); pty.Send("\x1b");
                pty.Wait("Write a message", initiallyEmpty);
                pty.Send("native delete request"); Thread.Sleep(150); pty.Send("\r");
                pty.Wait("Native completed.");
                int openSaved = pty.Mark(); pty.Send("/resume"); Thread.Sleep(150); pty.Send("\r");
                pty.Wait("native delete request", openSaved);
                int confirmDelete = pty.Mark(); pty.Send("\x04");
                pty.Wait("Delete conversation and files, stop processes?", confirmDelete);
                int deleted = pty.Mark(); pty.Send("\r");
                pty.Wait("No saved conversations", deleted);
                int afterDelete = pty.Mark(); pty.Send("\x1b");
                pty.Wait("Write a message", afterDelete);
                int kept = pty.Mark(); pty.Send("still in");
                pty.Wait("still in", kept);
                pty.Send("\x03"); pty.Send(" composer");
                pty.Wait("still in composer", kept);
                pty.Send("\x11");
                pty.Wait("NATIVE_DELETE_RESTORED");
                pty.Finish(true);
            } else if (scenario == "owner-death") {
                pty.Wait("NATIVE_OWNER_READY");
                pty.Kill(); Thread.Sleep(1200);
                pty.Start(executable, directory, "verify-owner-death");
                pty.Wait("NATIVE_OWNER_RESTORED");
                pty.Finish(true);
            } else if (scenario == "title-variants") {
                pty.Wait("NATIVE_TITLE_VARIANTS_RESTORED");
                pty.Finish(true);
            } else {
                pty.Wait("NATIVE_GUARDIAN_RESTORED");
                pty.Finish(true);
            }
            if (scenario.StartsWith("startup-setup-") || scenario.StartsWith("setup-"))
                pty.EnsureNoTitle(scenario);
            else if (scenario == "title-variants")
                pty.EnsureTitleVariants();
            else
                pty.EnsureTitles(scenario, scenario == "interactive" ? 2 : 1, !scenario.StartsWith("startup-"));
        }
    }

    public void Dispose() {
        if (process != IntPtr.Zero) { TerminateProcess(process, 19); WaitForSingleObject(process, 3000); CloseHandle(process); }
        if (console != IntPtr.Zero) { ClosePseudoConsole(console); console = IntPtr.Zero; }
        if (input != null) input.Dispose();
        if (reader != null && !reader.Join(3000)) throw new IOException("ConPTY reader did not close");
    }
}
