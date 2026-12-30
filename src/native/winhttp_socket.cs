// One WebSocket connection per helper process, selected by the arguments `socket`
// and an idle limit in milliseconds, after which the helper exits without a frame.
// Stdin: base64 URL, header count, base64 name/value pairs, then for each message
// its byte length on a line and its UTF-8 bytes. Closing stdin ends the helper.
// Stdout, in the frames of winhttp.cs: 'A' once connected, 'D' per whole message,
// and 'E' with the reason when the connection ends.
using System;
using System.IO;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static partial class JecodeHttp {
    const uint UpgradeToWebSocket = 114;
    const uint StatusCodeNumber = 19 | 0x20000000;
    const uint BinaryMessage = 0;
    const uint Utf8Message = 2;
    const uint CloseMessage = 4;
    const uint SwitchingProtocols = 101;
    const int SocketMessageLimit = 64 * 1024 * 1024;

    [DllImport("winhttp.dll", SetLastError = true)]
    static extern bool WinHttpSetOption(IntPtr handle, uint option, IntPtr value, uint size);
    [DllImport("winhttp.dll", SetLastError = true)]
    static extern bool WinHttpQueryHeaders(IntPtr request, uint info, IntPtr name,
        ref uint value, ref uint size, IntPtr index);
    [DllImport("winhttp.dll", SetLastError = true)]
    static extern IntPtr WinHttpWebSocketCompleteUpgrade(IntPtr request, IntPtr context);
    [DllImport("winhttp.dll")]
    static extern uint WinHttpWebSocketSend(IntPtr socket, uint type, byte[] buffer, uint length);
    [DllImport("winhttp.dll")]
    static extern uint WinHttpWebSocketReceive(IntPtr socket, byte[] buffer, uint length,
        out uint read, out uint type);

    // Environment.TickCount of the last message in either direction.
    static int activity;
    static int sendsInFlight;
    // The idle check must not use an old timestamp after a sender starts.
    static readonly object activityLock = new object();

    static int ServeSocket(int idleLimit) {
        using (var input = new BufferedStream(Console.OpenStandardInput()))
        using (var output = Console.OpenStandardOutput()) {
            try {
                if (idleLimit <= 0) throw new InvalidDataException("Native HTTP request is invalid");
                Uri uri = new Uri(DecodeText(Required(input)), UriKind.Absolute);
                if ((uri.Scheme != "http" && uri.Scheme != "https")
                    || string.IsNullOrEmpty(uri.Host)
                    || !string.IsNullOrEmpty(uri.UserInfo))
                    throw new InvalidDataException("Native HTTP URL is invalid");
                int count = Number(Required(input));
                if (count > 1000) throw new InvalidDataException("Native HTTP request is invalid");
                var exchange = new Exchange();
                for (int i = 0; i < count; i++) ReadHeader(input, exchange);
                IntPtr socket = Upgrade(uri, exchange);
                Touch();
                int check = idleLimit / 4 + 1;
                using (new Timer(_ => ExitWhenIdle(idleLimit), null, check, check)) {
                    Frame(output, 'A', null, 0);
                    var sender = new Thread(() => SendMessages(input, socket));
                    sender.IsBackground = true;
                    sender.Start();
                    ReceiveMessages(socket, output);
                }
            } catch (Exception error) {
                byte[] message = Encoding.UTF8.GetBytes(Describe(error));
                try {
                    Frame(output, 'E', message, message.Length);
                } catch (IOException) {
                    // The parent stopped reading; nothing is left to report to.
                }
            }
        }
        return 1;
    }

    static IntPtr Upgrade(Uri uri, Exchange exchange) {
        // HTTP/1.1 is the session default, which the upgrade requires.
        IntPtr session = OpenSession(uri, true);
        IntPtr connection = WinHttpConnect(session, uri.Host, checked((ushort)uri.Port), 0);
        Require(connection, "connect");
        IntPtr request = WinHttpOpenRequest(connection, "GET", uri.PathAndQuery, IntPtr.Zero,
            IntPtr.Zero, IntPtr.Zero, uri.Scheme == "https" ? Secure : 0);
        Require(request, "request");
        // The parent bounds the upgrade and silence; messages may arrive minutes apart.
        Check(WinHttpSetTimeouts(request, 10000, 10000, 30000, 0), "timeouts");
        uint disabled = DisableCookiesRedirectsAuth;
        Check(WinHttpSetOption(request, DisableFeature, ref disabled, sizeof(uint)), "features");
        if (uri.Scheme == "https") {
            uint revocation = EnableSslRevocation;
            Check(WinHttpSetOption(request, EnableFeature, ref revocation, sizeof(uint)), "revocation");
        }
        Check(WinHttpSetOption(request, UpgradeToWebSocket, IntPtr.Zero, 0), "upgrade");
        foreach (string[] header in exchange.Headers) {
            Check(WinHttpAddRequestHeaders(request, header[0] + ": " + header[1] + "\r\n",
                UInt32.MaxValue, AddHeader), "header");
        }
        Check(WinHttpSendRequest(request, null, 0, IntPtr.Zero, 0, 0, IntPtr.Zero), "send");
        Check(WinHttpReceiveResponse(request, IntPtr.Zero), "receive");
        uint status = 0, size = sizeof(uint);
        Check(WinHttpQueryHeaders(request, StatusCodeNumber, IntPtr.Zero, ref status, ref size, IntPtr.Zero),
            "status");
        if (status != SwitchingProtocols)
            throw new IOException("Native HTTP socket was refused (HTTP " + status + ")");
        IntPtr socket = WinHttpWebSocketCompleteUpgrade(request, IntPtr.Zero);
        Require(socket, "upgrade");
        WinHttpCloseHandle(request);
        return socket;
    }

    static void Touch() {
        lock (activityLock) activity = Environment.TickCount;
    }

    // The parent replaces a connection that ended, so leaving is always safe:
    // a message already read counts as activity and one still unread is sent again.
    static void ExitWhenIdle(int idleLimit) {
        lock (activityLock) {
            if (Interlocked.CompareExchange(ref sendsInFlight, 0, 0) == 0
                && unchecked(Environment.TickCount - activity) >= idleLimit)
                Environment.Exit(0);
        }
    }

    // Owns stdin, so a parent that exits ends the helper even while it waits for a message.
    static void SendMessages(Stream input, IntPtr socket) {
        try {
            for (;;) {
                string line = Line(input);
                if (line == null) Environment.Exit(0);
                Touch();
                int length = Number(line);
                if (length > SocketMessageLimit) break;
                byte[] message = new byte[length];
                for (int filled = 0; filled < message.Length;) {
                    int read = input.Read(message, filled, message.Length - filled);
                    if (read <= 0) Environment.Exit(0);
                    filled += read;
                }
                Interlocked.Increment(ref sendsInFlight);
                Touch();
                uint error;
                try {
                    error = WinHttpWebSocketSend(socket, Utf8Message, message, (uint)message.Length);
                } finally {
                    Touch();
                    Interlocked.Decrement(ref sendsInFlight);
                }
                // Closing the handle fails the receive that reports to the parent.
                if (error != 0) break;
            }
        } catch (Exception) {
            // Reported the same way below.
        }
        WinHttpCloseHandle(socket);
    }

    static void ReceiveMessages(IntPtr socket, Stream output) {
        byte[] buffer = new byte[65536];
        var message = new MemoryStream();
        for (;;) {
            uint read, type;
            uint error = WinHttpWebSocketReceive(socket, buffer, (uint)buffer.Length, out read, out type);
            if (error != 0) throw new IOException("Native HTTP socket failed (" + error + ")");
            if (type == CloseMessage) throw new IOException("Native HTTP socket was closed");
            Touch();
            if (message.Length + read > SocketMessageLimit)
                throw new IOException("Native HTTP socket message exceeded limit");
            message.Write(buffer, 0, (int)read);
            if (type == Utf8Message || type == BinaryMessage) {
                Frame(output, 'D', message.GetBuffer(), (int)message.Length);
                message.SetLength(0);
            }
        }
    }
}
