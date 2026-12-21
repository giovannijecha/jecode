#!/bin/sh
# Type-checks and lints the Apple silicon Rust code from another Unix host.
# It needs the ARM64 target from rustup, but no Apple SDK: a stand-in
# compiler writes the empty files that build.rs embeds. The C and Objective-C
# adapters are therefore NOT compiled and nothing runs; only macOS CI covers those.
set -eu

directory=target/macos-rust-check
mkdir -p "$directory"
stub=$(cd "$directory" && pwd)/empty-output-cc
cat > "$stub" <<'EOF'
#!/bin/sh
while [ "$#" -gt 0 ]; do
    if [ "$1" = -o ]; then : > "$2"; fi
    shift
done
EOF
chmod +x "$stub"

export CC_aarch64_apple_darwin="$stub" CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER="$stub"
cargo clippy --locked --offline --all-targets --target aarch64-apple-darwin -- -D warnings
