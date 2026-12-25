// Conversation mode and the saved default through the production ConPTY renderer.
public sealed partial class JecodeTestPty {
    void Command(string command) {
        Send(command);
        Thread.Sleep(120);
        Send("\r");
    }

    void Modes() {
        Wait("Write a message");
        Wait("Inspect · ");
        Command("/mode");
        Wait("new conversations use Inspect");
        Wait("Read project files and consult the web");
        Wait("Edit and run commands as your user");
        int narrowed = Mark();
        Resize(44, 12);
        Wait("Mode", narrowed);
        Send("\x1b");
        Thread.Sleep(200);
        Resize(80, 24);
        Command("/settings");
        Wait("Default mode");
        int defaults = Mark();
        Send("2");
        Wait("Edit and run commands as your user", defaults);
        int saved = Mark();
        Command("full");
        Wait("Default mode    Full", saved);
        Send("\x1b");
        Wait("this conversation stays Inspect", saved);
        int menu = Mark();
        Command("/mode");
        Wait("new conversations use Full", menu);
        int applied = Mark();
        Command("full");
        Wait("Inspect → Full", applied);
        Wait("Full · ", applied);
        Command("make the first file");
        Wait("Native first call complete.");
        int inspect = Mark();
        Command("/mode inspect");
        Wait("Full → Inspect", inspect);
        Wait("Inspect · ", inspect);
        Command("make the second file");
        Wait("Native second call complete.");
        Send("kept draft");
        Wait("kept draft");
        Send("\x11");
        Wait("NATIVE_MODES_RESTORED");
        Finish(true);
    }
}
