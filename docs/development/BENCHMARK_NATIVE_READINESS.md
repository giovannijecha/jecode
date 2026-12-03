# Native readiness for the benchmark lab

Use the readiness launcher after staging a pilot in the dedicated Windows/WSL
lab. The lab workspace holds the local staging tools and retained campaign data.
The reviewed checkout supplies the readiness scripts.

```powershell
$lab = 'PATH_TO_LOCAL_LAB_WORKSPACE'
./tools/benchmark-pilot-ready.ps1 -Action Probe -LabWorkspace $lab -RunId $id -JecodeOutDir $outDir
```

`Probe` accepts staged and historical pilot checkpoints for offline diagnosis.
It uses the staged image digest, the image's configured user, and the staged
read-only agent, ACP and OS runtime binds on the quota daemon. It checks the
effective UID, runtime digests, native version and ACP v1 initialization.
The Codex profile checks its mounted code-mode host with help and closed stdin.
The Jecode profiles send a known SHA-256 vector and a random-byte request to
the exact crypto helper embedded in the staged build. Pass its build-script
`OUT_DIR` as `$outDir`: an absolute WSL path inside
`/var/lib/jecode-benchmark/builds/`. Omit `-JecodeOutDir` for other profiles.

For a new build, save Cargo's JSON lines from the invocation producing the
staged executable, for example:

```sh
cargo build --release --locked --offline --target-dir /output \
  --message-format=json-render-diagnostics > /output/cargo-release.jsonl
```

From the reviewed checkout, use Node.js 22 or newer to extract the directory:

```sh
node tools/npm/release.mjs out-dir /output/release/jecode /output/cargo-release.jsonl
```

Use the executable path **as seen by Cargo**. The second argument is the actual
location of the saved log on the machine running Node. If Cargo ran in a
container with `/output` bound to a lab build directory, translate the `/output`
prefix in the reported path to the source of that bind before passing it to
the launcher. For a retained build without Cargo messages, supply the already
known directory of that build; do not rebuild or change its pinned inputs.
The probe rejects a missing, empty, or mismatched helper rather than searching
older build directories.

For the Jecode and Codex profiles, the staged ACP Python loads the OS OpenSSL
libraries and initializes a TLS context with OpenSSL's default verification
paths. The check expects a default CA bundle and requires parsed CA certificates
in the store because the OpenSSL call can return success with an empty store.
It records the compiled paths, the bundle digest when available,
and the number of loaded CA certificates. It rejects certificate environment
overrides from the staged configuration or image. The Claude profile runs the
native version and ACP checks for its own runtime.

Use `Run` as the launch entry point for a fresh, reviewed pilot. It runs the
same offline probe and invokes the local pilot launcher only after a pass.
The staged Harbor configuration must point to the checked task and one attempt.
The local pilot selects the task network and starts Harbor after the campaign's
account and quota checks.

```powershell
./tools/benchmark-pilot-ready.ps1 -Action Run -LabWorkspace $lab -RunId $id -JecodeOutDir $outDir
```

The readiness sandbox uses Docker's `none` network, local images, and a scratch
home. Receipts are written to a new directory per check under
`/var/lib/jecode-benchmark/native-readiness/` inside WSL. They include the
staging and runtime digests, effective UID and GID, individual outcomes, and the
probe container's retirement status. If Docker loses the create response, the
launcher checks the expected name, image and ownership label to recover the
exact ID for cleanup. `public_https: "not_run"`, `account_access: false`, and
`model_requests: 0` describe the offline phase.
Record any authorized public HTTPS diagnostic separately from offline readiness
and any later model-access check.

Run the focused driver tests with `python3 -B tools/benchmark-native-readiness.tests.py`.

For a regression check, probe the original React staging, a disposable copy
with the OS libraries and only the system CA path, and the corrected staging
with the bundle at both paths. The first should report unavailable crypto and
TLS, the second should pass crypto and load zero CA certificates, and the third
should pass both. Preserve the original campaign and give any changed build or
protocol a distinct campaign before running model trials.
