public sealed partial class JecodeTestPty {
    public static void RunNpm(string node, string launcher, string directory) {
        using (var pty = new JecodeTestPty()) {
            pty.Start(node, directory, "npm-launcher", launcher);
            pty.Wait("Write a message");
            int draft = pty.Mark(); pty.Send("router");
            pty.Wait("router", draft);
            int narrow = pty.Mark(); pty.Resize(44, 12);
            pty.Wait("router", narrow);
            int restored = pty.Mark(); pty.Resize(80, 24);
            pty.Wait("router", restored);
            int cleared = pty.Mark(); pty.Send("\x15");
            pty.Wait("Write a message", cleared);
            pty.Send("\x11");
            pty.Finish(true);
            pty.AssertAlternateScreenRestored();
        }
    }

    void AssertAlternateScreenRestored() {
        lock (gate) {
            string text = received.ToString();
            int entered = Count(text, "\x1b[?1049h");
            int left = Count(text, "\x1b[?1049l");
            if (entered == 0 || entered != left)
                throw new IOException("npm launcher did not restore alternate screen: " + entered + " entries, " + left + " exits");
        }
    }

    static int Count(string text, string needle) {
        int count = 0, offset = 0;
        while ((offset = text.IndexOf(needle, offset, StringComparison.Ordinal)) >= 0) {
            count++; offset += needle.Length;
        }
        return count;
    }
}
