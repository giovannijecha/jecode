#!/bin/sh
set -eu
# Developer-only build step; end users receive the prebuilt executable.
script_dir=$(CDPATH= cd "$(dirname "$0")" && pwd -P)
cd "$script_dir"
target_root=${CARGO_TARGET_DIR:-"$script_dir/target"}
if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != x86_64 ]; then
    printf 'PACKAGE.sh supports only Linux x86_64. Use PACKAGE.ps1 on Windows x64.\n' >&2
    exit 1
fi
triple=x86_64-unknown-linux-gnu
if [ -n "${CARGO_BUILD_TARGET:-}" ] || ! host_info=$(rustc -vV) ||
    ! printf '%s\n' "$host_info" | grep -Fxq "host: $triple"; then
    printf 'Packaging requires native x86_64-unknown-linux-gnu Rust with CARGO_BUILD_TARGET unset.\n' >&2
    exit 2
fi
package=$target_root/package/jecode-linux-x86_64
if [ -e "$package" ] || [ -L "$package" ]; then
    printf 'Package destination already exists: %s\n' "$package" >&2
    exit 1
fi

# Override Cargo configuration so the copied file is the one just built.
cargo build --release --locked --offline --target "$triple" --target-dir "$target_root"
binary=$target_root/$triple/release/jecode
if [ ! -f "$binary" ]; then
    printf 'The native Linux release executable was not produced.\n' >&2
    exit 1
fi

set --
while IFS= read -r relative || [ -n "$relative" ]; do
    case "/$relative/" in
        *//*|*/./*|*/../*|*\\*|*:*)
            printf 'Invalid package documentation path: %s\n' "$relative" >&2
            exit 1 ;;
    esac
    entry=$script_dir/docs/$relative
    if [ ! -f "$entry" ]; then
        printf 'Missing package documentation file: %s\n' "$relative" >&2
        exit 1
    fi
    while [ "$entry" != "$script_dir" ]; do
        if [ -L "$entry" ]; then
            printf 'Linked package documentation path: %s\n' "$relative" >&2
            exit 1
        fi
        entry=${entry%/*}
    done
    set -- "$@" "$relative"
done < "$script_dir/tools/package-docs.txt"
if [ "$#" -eq 0 ]; then
    printf 'Package documentation list is empty.\n' >&2
    exit 1
fi

mkdir -p "$(dirname "$package")"
mkdir "$package"
cp "$binary" "$package/jecode"
cp "$script_dir/INSTALL.sh" "$script_dir/LICENSE" "$script_dir/README.md" \
    "$script_dir/CHANGELOG.md" "$script_dir/SECURITY.md" "$script_dir/CONTRIBUTING.md" \
    "$script_dir/CODE_OF_CONDUCT.md" "$package/"
for relative in "$@"; do
    mkdir -p "$package/docs/$(dirname "$relative")"
    cp "$script_dir/docs/$relative" "$package/docs/$relative"
done
chmod 755 "$package/jecode"
digest=$(sha256sum < "$package/jecode")
printf '%s  jecode\n' "${digest%% *}" > "$package/SHA256SUMS"
printf 'Prepared local package: %s\n' "$package"
