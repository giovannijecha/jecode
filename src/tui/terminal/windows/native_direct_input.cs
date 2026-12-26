public sealed partial class JecodeTestPty {
    void TerminalProcess(string directory, bool stop) {
        Wait("Write a message");
        Command("start terminal");
        Wait("Native terminal started.");
        int opened = Mark();
        Command("/process");
        Wait("1 running · 0 recent", opened);
        Send("\r");
        Wait("NATIVE_PASSWORD_READY", opened);
        Wait("Tab errors", opened);
        EnsureNoText("i input", opened);
        int finished;
        if (stop) {
            int errors = Mark(); Send("\t");
            Wait("Tab output", errors);
            int output = Mark(); Send("\t");
            Wait("NATIVE_PASSWORD_READY", output);
            Send("\x04"); Wait("Enter stop", output);
            Resize(44, 12);
            int cancel = Mark(); Send("\x1b");
            Wait("NATIVE_PASSWORD_READY", cancel);
            Resize(80, 24);
            int confirm = Mark(); Send("\x04");
            Wait("Enter stop", confirm);
            finished = Mark(); Send("\r");
            Wait("stopped", finished);
        } else {
            File.WriteAllText(Path.Combine(directory, "password-ready"), "");
            Wait("NATIVE_PTY_DONE", opened);
            Wait("NATIVE_SECOND_READY", opened);
            int folded = Mark(); Send("\x1b");
            Wait("Enter output", folded);
            int reopened = Mark(); Send("\r");
            Wait("NATIVE_SECOND_READY", reopened);
            finished = Mark();
            File.WriteAllText(Path.Combine(directory, "finish-ready"), "");
            Wait("NATIVE_PTY_END", finished);
            Wait("exited 0", finished);
        }
        Wait("0 running · 1 recent", finished);
        int list = Mark(); Send("\x1b");
        Wait("Enter output", list);
        int closed = Mark(); Send("\x1b");
        Wait("Write a message", closed);
        if (stop) {
            // Explicit stops wait for the user. Natural completion wakes the model.
            EnsureNoText("Native terminal finished.", finished);
            Command("check the stopped process");
        }
        Wait("Native terminal finished.", finished);
        // The reply can render before the worker returns. Force a fresh
        // composer frame, then wait for idle rather than its busy placeholder.
        int idle = Mark();
        Resize(81, 24);
        Wait("Write a message", idle);
        Send("kept draft"); Wait("kept draft");
        Send("\x11");
        Wait("NATIVE_DIRECT_INPUT_RESTORED");
        Finish(true);
        EnsureNoText("NATIVE_SECRET_42", 0);
        EnsureNoText("[ESC]", opened);
    }
}
