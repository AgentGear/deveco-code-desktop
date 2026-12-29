#!/bin/sh
set -eu
LC_ALL=C
LANG=C
export LC_ALL LANG

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
VERSION=${VERSION:-0.0.1}
MACHINE=${ARCH:-$(uname -m)}
case "$MACHINE" in
    x86_64|amd64|x64)
        PACKAGE_ARCH=x64
        RUNTIME_PLATFORM=linux-x64
        ;;
    aarch64|arm64)
        PACKAGE_ARCH=arm64
        RUNTIME_PLATFORM=linux-arm64
        ;;
    *)
        PACKAGE_ARCH=$MACHINE
        RUNTIME_PLATFORM="linux-$MACHINE"
        ;;
esac
DEFAULT_WORKSPACE=${DEFAULT_WORKSPACE:-@bundle/example}
BIN=${BIN:-$ROOT/target/release/deveco-rune}
DIST=${DIST_DIR:-$ROOT/dist}
APP_NAME="DevEco Code Desktop"
PACKAGE_NAME="DevEco-Code-Desktop-$VERSION-linux-$PACKAGE_ARCH"
PACKAGE_DIR="$DIST/$PACKAGE_NAME"
ARCHIVE="$DIST/$PACKAGE_NAME.tar.gz"

if [ "${SKIP_BUILD:-0}" != "1" ]; then
    echo "building release binary: cargo build --release -p deveco-rune"
    (
        cd "$ROOT"
        env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 \
            cargo build --release -p deveco-rune --locked --offline
    )
fi

if [ ! -x "$BIN" ]; then
    echo "release binary not found: $BIN" >&2
    echo "run: cargo build --release -p deveco-rune (or unset SKIP_BUILD)" >&2
    exit 1
fi
if [ "$DEFAULT_WORKSPACE" != "@bundle/example" ] && [ ! -d "$DEFAULT_WORKSPACE" ]; then
    echo "default workspace is not a directory: $DEFAULT_WORKSPACE" >&2
    exit 1
fi

AGENT_RUNTIME="$ROOT/integrations/deveco-code/runtime/$RUNTIME_PLATFORM"
if [ ! -x "$AGENT_RUNTIME/bin/deveco" ]; then
    echo "built-in deveco-code runtime not found: $AGENT_RUNTIME" >&2
    echo "run: scripts/build-deveco-code.sh" >&2
    exit 1
fi

mkdir -p "$DIST"
rm -rf "$PACKAGE_DIR"
mkdir -p "$PACKAGE_DIR/resources" \
    "$PACKAGE_DIR/share/applications" \
    "$PACKAGE_DIR/share/icons/hicolor/512x512/apps"

cp "$BIN" "$PACKAGE_DIR/deveco-code-desktop"
chmod 755 "$PACKAGE_DIR/deveco-code-desktop"
if command -v strip >/dev/null 2>&1; then
    strip "$PACKAGE_DIR/deveco-code-desktop" 2>/dev/null || true
fi

echo "bundling deveco-code runtime: $AGENT_RUNTIME"
cp -R "$AGENT_RUNTIME" "$PACKAGE_DIR/resources/agent"
chmod 755 "$PACKAGE_DIR/resources/agent/bin/deveco"
find "$PACKAGE_DIR/resources/agent" -name ".DS_Store" -type f -delete

if [ "$DEFAULT_WORKSPACE" = "@bundle/example" ]; then
    cp -R "$ROOT/examples/generic-workspace" "$PACKAGE_DIR/resources/example-workspace"
    rm -rf "$PACKAGE_DIR/resources/example-workspace/.homegraph"
    find "$PACKAGE_DIR/resources/example-workspace" -name ".DS_Store" -type f -delete
else
    mkdir -p "$PACKAGE_DIR/resources/example-workspace"
fi

if [ -f "$ROOT/packaging/AppIcon-512.png" ]; then
    cp "$ROOT/packaging/AppIcon-512.png" \
        "$PACKAGE_DIR/share/icons/hicolor/512x512/apps/deveco-code-desktop.png"
elif [ -f "$ROOT/packaging/AppIcon.png" ]; then
    cp "$ROOT/packaging/AppIcon.png" \
        "$PACKAGE_DIR/share/icons/hicolor/512x512/apps/deveco-code-desktop.png"
fi

BUILD_STAMP=$(date '+%Y-%m-%d %H:%M')
printf '%s\n' "$BUILD_STAMP" > "$PACKAGE_DIR/resources/build-info.txt"
echo "build stamp: $BUILD_STAMP"

cat > "$PACKAGE_DIR/share/applications/deveco-code-desktop.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=$APP_NAME
Comment=DevEco Code Desktop AI IDE
Exec=deveco-code-desktop %F
Icon=deveco-code-desktop
Terminal=false
Categories=Development;IDE;
StartupNotify=true
EOF

cat > "$PACKAGE_DIR/resources/README.txt" <<EOF
DevEco Code Desktop $VERSION (Linux $PACKAGE_ARCH)

直接运行：
  ./deveco-code-desktop

默认会打开随应用分发的示例工作区（首次运行复制到
~/.config/deveco-code-desktop/workspaces/example-workspace）。
也可以指定工作区：
  ./deveco-code-desktop --workspace /path/to/project
或设置环境变量 DEVECO_RUNE_WORKSPACE。

内置 deveco-code AI 运行时位于 resources/agent/。
运行需要系统提供 libxkbcommon0 与 libwayland-client0；
X11 环境还需要 libxkbcommon-x11-0。

可选：安装到当前用户目录
  mkdir -p ~/.local/opt
  cp -R "DevEco-Code-Desktop-$VERSION-linux-$PACKAGE_ARCH" ~/.local/opt/deveco-code-desktop
  ln -sf ~/.local/opt/deveco-code-desktop/deveco-code-desktop ~/.local/bin/deveco-code-desktop
  cp ~/.local/opt/deveco-code-desktop/share/applications/deveco-code-desktop.desktop ~/.local/share/applications/
  mkdir -p ~/.local/share/icons/hicolor/512x512/apps
  cp ~/.local/opt/deveco-code-desktop/share/icons/hicolor/512x512/apps/deveco-code-desktop.png \\
      ~/.local/share/icons/hicolor/512x512/apps/
  update-desktop-database ~/.local/share/applications 2>/dev/null || true

卸载时删除 ~/.local/opt/deveco-code-desktop、~/.local/bin/deveco-code-desktop
以及对应的 .desktop 与图标文件。
EOF

rm -f "$ARCHIVE"
(cd "$DIST" && tar -czf "$(basename "$ARCHIVE")" "$PACKAGE_NAME")

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1"
    else
        shasum -a 256 "$1"
    fi
}
CHECKSUM=$(cd "$DIST" && sha256_file "$(basename "$ARCHIVE")")
printf '%s\n' "$CHECKSUM" > "$DIST/SHA256SUMS.txt"

echo "Created:"
echo "  $PACKAGE_DIR"
echo "  $ARCHIVE"
