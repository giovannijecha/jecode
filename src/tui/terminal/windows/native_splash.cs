public sealed partial class JecodeTestPty {
    public void Splash() {
        WaitFast("Write a message");
        int full = Mark();
        Resize(100, 32);
        WaitFast("Write a message", full);
        CaptureSplash("full");
        int narrow = Mark();
        Resize(44, 12);
        WaitFast("Write a message", narrow);
        CaptureSplash("narrow");
        int restored = Mark();
        Resize(100, 32);
        WaitFast("Write a message", restored);
        EnsureNoText("Recent in this folder", 0);
        EnsureNoText(">_ jecode", 0);
        EnsureNoText("Alt+V image", 0);
        EnsureNoText("AGENTS.md", 0);
        int commands = Mark();
        Send("burst draft\x07");
        WaitFast("/model", commands);
        int returned = Mark();
        Send("\x1b");
        WaitFast("burst draft", returned);
        Send("\x15");
        WaitFast("Write a message", returned);
        int prompted = Mark();
        Send("first prompt");
        WaitFast("first prompt", prompted);
        int submitted = Mark();
        Send("\r");
        WaitFast("Fixture answered.", submitted);
        WaitFast("Write a message", submitted);
        EnsureNoText(">_ jecode", prompted);
        CaptureSplash("after");
        Send("\x11");
        WaitFast("NATIVE_STARTUP_RESTORED");
        WaitFast("jecode resume ", prompted);
        EnsureNoText("jecode closed", 0);
        Finish(true);
    }

    void CaptureSplash(string stage) {
        var prefix = Environment.GetEnvironmentVariable("JECODE_STARTUP_CAPTURE");
        if (!String.IsNullOrEmpty(prefix)) {
            lock (gate) File.WriteAllText(prefix + "." + stage + ".vt", received.ToString());
        }
    }
}
