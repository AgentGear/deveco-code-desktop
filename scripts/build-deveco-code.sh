#!/bin/sh
# Build the embedded Rust deveco-code AI service runtime.
#
# The service is implemented natively in this repository (`packages/server`,
# crate `deveco-server`) based on the protocol and behavior of
# https://atomgit.com/openharmony-sig/deveco-code (develop). No Bun/TypeScript
# runtime is required any more.
#
# Installs the standalone binary into:
#   integrations/deveco-code/runtime/<os>-<arch>/bin/deveco
# along with the bundled models catalog in ../resources/models.dev.json
#
# Usage: scripts/build-deveco-code.sh [--target=<platform>]
#   --target=<platform>  darwin-arm64 | darwin-x64 | win32-x64 | linux-x64
set -eu
LC_ALL=C
LANG=C
export LC_ALL LANG

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
RUNTIME_ROOT=${DEVECO_CODE_RUNTIME_ROOT:-$ROOT/integrations/deveco-code/runtime}
CARGO=${CARGO:-cargo}
MODELS_JSON=$ROOT/packages/server/resources/models.dev.json
RESOURCES_DIR=$ROOT/packages/server/resources

TARGET=""
for arg in "$@"; do
    case "$arg" in
        --clone)
            echo "note: --clone is ignored; the Rust service lives in packages/server"
            ;;
        --target=*) TARGET=${arg#--target=} ;;
        *)
            echo "unknown argument: $arg" >&2
            echo "usage: scripts/build-deveco-code.sh [--target=<platform>]" >&2
            exit 2
            ;;
    esac
done

HOST_OS=$(uname -s)
HOST_ARCH=$(uname -m)
case "$HOST_OS-$HOST_ARCH" in
    Darwin-arm64) NATIVE_HOST=darwin-arm64 ;;
    Darwin-x86_64) NATIVE_HOST=darwin-x64 ;;
    Linux-x86_64) NATIVE_HOST=linux-x64 ;;
    MINGW*-x86_64|MSYS*-x86_64|CYGWIN*-x86_64) NATIVE_HOST=win32-x64 ;;
    *)
        echo "unsupported build host: $HOST_OS-$HOST_ARCH" >&2
        exit 1
        ;;
esac
PLATFORM=${TARGET:-$NATIVE_HOST}
case "$PLATFORM" in
    darwin-arm64|darwin-x64|win32-x64|linux-x64) ;;
    *)
        echo "unsupported target: $PLATFORM" >&2
        exit 1
        ;;
esac

if [ ! -f "$MODELS_JSON" ]; then
    echo "missing models catalog: $MODELS_JSON" >&2
    exit 1
fi

TARGET_ARGS=""
TARGET_DIR=""
if [ "$PLATFORM" != "$NATIVE_HOST" ]; then
    case "$PLATFORM" in
        darwin-arm64) RUST_TRIPLE=aarch64-apple-darwin ;;
        darwin-x64) RUST_TRIPLE=x86_64-apple-darwin ;;
        linux-x64) RUST_TRIPLE=x86_64-unknown-linux-gnu ;;
        win32-x64) RUST_TRIPLE=x86_64-pc-windows-gnu ;;
    esac
    TARGET_ARGS="--target $RUST_TRIPLE"
    TARGET_DIR="$ROOT/target/$RUST_TRIPLE/release"
else
    TARGET_DIR="$ROOT/target/release"
fi

echo "building Rust deveco-server for $PLATFORM"
(
    cd "$ROOT"
    # shellcheck disable=SC2086
    "$CARGO" build -p deveco-server --release --locked $TARGET_ARGS
)

if [ "$PLATFORM" = "win32-x64" ]; then
    BUILT_BIN="$TARGET_DIR/deveco-server.exe"
    BIN_NAME="deveco.exe"
else
    BUILT_BIN="$TARGET_DIR/deveco-server"
    BIN_NAME="deveco"
fi
if [ ! -f "$BUILT_BIN" ]; then
    echo "build did not produce $BUILT_BIN" >&2
    exit 1
fi

VERSION=$("$BUILT_BIN" --version 2>/dev/null | head -1 | tr -d '\r' || true)
if [ -z "$VERSION" ]; then
    # Cross-compiled binaries cannot run on this host; fall back to the crate version.
    VERSION=$(awk -F'"' '/^version = /{print $2; exit}' "$ROOT/Cargo.toml" 2>/dev/null || true)
fi
[ -n "$VERSION" ] || VERSION=unknown

DEST="$RUNTIME_ROOT/$PLATFORM"
echo "installing $VERSION into $DEST"
rm -rf "$DEST"
mkdir -p "$DEST/bin" "$DEST/resources"
cp "$BUILT_BIN" "$DEST/bin/$BIN_NAME"
cp "$MODELS_JSON" "$DEST/resources/models.dev.json"
cp -R "$RESOURCES_DIR/skills" "$DEST/resources/skills"
cp -R "$RESOURCES_DIR/prompts" "$DEST/resources/prompts"
cp -R "$RESOURCES_DIR/sdd" "$DEST/resources/sdd"
cp -R "$RESOURCES_DIR/ui-verification" "$DEST/resources/ui-verification"
if [ "$PLATFORM" != "win32-x64" ]; then
    chmod 755 "$DEST/bin/$BIN_NAME"
fi

BUILT_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
cat > "$DEST/BUILD-INFO.json" <<EOF
{
  "name": "deveco-code",
  "implementation": "rust",
  "crate": "deveco-server",
  "protocol": "https://atomgit.com/openharmony-sig/deveco-code",
  "branch": "develop",
  "version": "$VERSION",
  "platform": "$PLATFORM",
  "builtAt": "$BUILT_AT"
}
EOF

echo "built $VERSION ($PLATFORM)"
echo "  runtime: $DEST"
