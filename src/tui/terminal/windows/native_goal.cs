public partial class JecodeTestPty {
    public static void GoalFlow(string executable, string directory, string scenario) {
        using (var pty = new JecodeTestPty()) {
            pty.Start(executable, directory, scenario);
            pty.Wait("Goal paused");
            pty.Send("kept draft");
            pty.Wait("kept draft");
            pty.Send("\x07");
            pty.Wait("Filter");
            pty.Send("goal\r");
            pty.Wait("Verify export using Windows fixtures");
            pty.Wait("draft kept");
            int inspection = pty.Mark();
            pty.Send("\x1b");
            pty.Wait("Filter", inspection);
            int menu = pty.Mark();
            pty.Send("\x1b");
            pty.Wait("kept draft", menu);
            int clear = pty.Mark();
            pty.Send("\x03");
            pty.Wait("Ask anything", clear);
            pty.Resize(44, 24);

            const string replacement = "/goal Verify export using Linux fixtures";
            int typed = pty.Mark();
            pty.Send(replacement);
            pty.Wait(replacement, typed);
            int compare = pty.Mark();
            pty.Send("\r");
            pty.WaitPlain(text => text.Contains("Replace goal"), "first Goal confirmation", compare);
            pty.Wait("Proposed", compare);
            pty.Wait("Keep current", compare);
            pty.Wait("1–2 choose", compare);
            // Enter is not a decision. Escape must restore the submitted command.
            pty.Send("\r");
            int back = pty.Mark();
            pty.Send("\x1b");
            pty.Wait(replacement, back);
            pty.Wait("Enter run", back);
            int again = pty.Mark();
            pty.Send("\r");
            pty.WaitPlain(text => text.Contains("Replace goal"), "reopened Goal confirmation", again);
            pty.Send("1");
            pty.Wait("Goal replaced", again);
            // Return to the shell's original geometry before checking its saved screen.
            pty.Resize(80, 24);
            pty.Send("\x11");
            pty.Wait("NATIVE_GOAL_RESTORED");
            pty.Finish(true);
        }
    }
}
