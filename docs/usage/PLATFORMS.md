# Platform support

Jecode supports only Windows x64 and Linux x64. Platform
differences come from the native adapters described in
[Architecture](../development/ARCHITECTURE.md#native-boundaries). This page lists
system requirements, verification status and remaining platform limitations.

The last release for macOS was 0.11.2. You can still
[install it separately with npm](INSTALLATION.md#last-macos-release).

## Verification status

| Platform | Automated verification | Interactive and live use |
| --- | --- | --- |
| Windows, x86_64 | CI on pull requests from this repository, on Windows 11: build, formatting, Clippy, the full test suite and the ConPTY terminal fixtures. Opt-in browser and light-background fixtures run locally. | Primary development platform. Live ChatGPT and Claude sign-in, inference and token refresh have been exercised. |
| Linux, x86_64 | CI on pull requests from this repository: build, formatting, Clippy, the full test suite, the PTY terminal fixture and the native conversation scenarios. Browser fixtures and X11 clipboard transfer have been run locally. | Exercised under WSL on a native Linux filesystem, including live OpenAI and Anthropic conversations with API keys on Debian 10 and Ubuntu 26.04. Wayland clipboard access is implemented but has not been exercised with a real compositor. |

Both self-hosted `workspace-ci` runners reject fork code before workflow steps.
Queued, skipped or rejected checks do not establish verification. CI results
apply only to the revision they ran on; check the jobs for the revision you
are reviewing.

## Supported versions

Each floor is the oldest system Jecode promises to run on. Node.js 22 and 24 set
the same Linux floor and a lower Windows one.

| System | Floor | What sets it | Enforced by | Evidence |
| --- | --- | --- | --- | --- |
| Linux x86_64 | glibc 2.28 (Debian 10, RHEL 8, Ubuntu 20.04) | Node.js's own requirement. | CI links against a Debian 10 sysroot and runs the release under its `ld.so`. The release stage rejects any version requirement above 2.28 in the executable and its helpers; the npm launcher refuses an older glibc. | **Executed** under WSL2, on kernel 6.18, in unprivileged chroots of real images: the full test suite on Debian 10, AlmaLinux 8, Ubuntu 20.04, Ubuntu 22.04 and Debian 12, and the PTY fixture and conversation scenarios on the first three. Older kernels (Node.js asks for 4.18) have not been run. |
| Windows x64 | Windows 10 1809, build 17763 (and Server 2019) | ConPTY, for `bash` with `tty: true`. | The npm launcher and PowerShell scripts reject older builds. The release stage rejects a system library outside a reviewed list, and a test rejects a new P/Invoke until it has been reviewed. | **Static only.** Imports and P/Invokes were read from the build and compared with Microsoft's documented minimums; a Windows build older than the CI host's has not run Jecode. |

HTTP/2 needs Windows 10 1607, below the floor, so every supported Windows
system has it.

### Runtime and feature requirements

| Platform | Required | Needed only for some features |
| --- | --- | --- |
| Windows | The native console. | An available clipboard for `/copy` and clipboard images (Alt+V). |
| Linux | A VT-compatible terminal. The system OpenSSL libraries (`libssl.so.3` and `libcrypto.so.3`, or the 1.1 versions) for HTTPS and for hashing session data. Minimal container images often lack them. | `libX11.so.6` or `libwayland-client.so.0` for clipboard images (Alt+V or Ctrl+V), GdkPixbuf for image conversion, and a terminal that accepts OSC 52 for `/copy`. |

The npm launcher also needs Node.js 22 or later. A standalone executable does
not need Node.js.

## Platform limitations

- **Commands.** `bash` (both `command` and `executable`, including `tty: true`)
  requires [Full](MODES.md#full) on both platforms. The `/process` view shows
  a transcript of the output; it does not emulate full-screen applications.
- **Unix control sockets.** Interactive terminals need a native Unix temporary
  filesystem. Under WSL, Windows-backed mounts such as `/mnt/c` do not support
  them.
- **Windows to WSL.** `wsl.exe` does not automatically pass Jecode's `JECODE_TMP`
  and `TMPDIR` into the Linux command. Use a Linux temporary directory there,
  or explicitly share and translate the Windows paths with `WSLENV` when the
  command needs access to session files.
- **Clipboard.** Copying uses a bundled helper on Windows and the
  terminal's OSC 52 support on Linux. See [Copy and export](COPY_AND_EXPORT.md#platform-requirements).
- **Image attachments.** Windows uses a bundled helper. WSL tries Windows
  PowerShell through interop first, then the Linux helpers. Linux desktops use X11 or Wayland data
  control for clipboard images and GdkPixbuf for conversion. See
  [Attachments](ATTACHMENTS.md#platform-requirements).
- **File names.** Windows compares root prefixes without case. On Linux,
  differently spelled prefixes must identify the same directory on the
  filesystem. This preserves case-sensitive volumes and lets the filesystem
  resolve case and Unicode normalization aliases.
- **Stopping commands.** Windows ends a command's whole job. Linux ends every
  process left in the command's private session, including descendants in other
  process groups. When process descriptors are unavailable, Linux rechecks
  session membership before signaling each process. A Linux descendant that
  calls `setsid` leaves that scope and keeps running. Many build daemons do
  this on purpose. On WSL, Windows processes launched through interop are
  outside the Linux session too and can outlive `process stop`, a timeout,
  or conversation exit. If Jecode needs to supervise a Windows process tree,
  launch it from the native Windows build.
- **Connection deadline.** The native HTTP adapters apply a 10-second connection
  deadline; on Linux it bounds each address attempt.
- **Provider latency.** Both platforms keep HTTP adapters alive between requests
  and use the OpenAI Responses WebSocket. Windows uses HTTP/2. Linux uses
  HTTP/1.1 with Jecode's parser, connection cache and replay policy over system
  TLS. Provider latency has been measured only on Windows. See
  [Performance](../reports/PERFORMANCE_RESULTS.md#provider-transports).
