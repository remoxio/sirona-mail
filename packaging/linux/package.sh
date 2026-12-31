#!/bin/sh
# Builds the Linux release for this computer's processor in target/release: a
# folder with the program, the desktop-look helpers, the menu entry and icons;
# a tar.gz of it, which the app's updater installs; and SHA256SUMS beside it.
# BIN: a folder with sironamail (and the helpers) built elsewhere, as in
# Spark Commander's builder image (its packaging/linux/README.md); unset, built here.
set -eu
cd "$(dirname "$0")/../.."
ARCH=${ARCH:-$(uname -m)}
case "$ARCH" in
    x86_64 | aarch64) ;;
    *) echo "No Linux build for $ARCH." >&2; exit 1 ;;
esac
VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
if [ -z "${BIN:-}" ]; then
    [ "$ARCH" = "$(uname -m)" ] || { echo "BIN: a folder with the program built for $ARCH" >&2; exit 1; }
    cargo build --release --locked -p sm-app
    BIN=${CARGO_TARGET_DIR:-target}/release
fi

NAME=sirona-mail-$VERSION-linux-$ARCH
DIR=target/release/$NAME
rm -rf "$DIR"
mkdir -p "$DIR/share/applications" "$DIR/share/icons"
cp "$BIN/sironamail" "$DIR/"
# The desktop's own controls through its toolkit (gpui-helper's desktop-look), where it has them.
HELPERS=$(cargo metadata --format-version 1 | grep -o '"manifest_path":"[^"]*/desktop-look/Cargo.toml"' | head -1 | cut -d'"' -f4 | sed 's|/Cargo.toml$|/helpers|')
for helper in desktop-look-qt:Qt6Widgets desktop-look-gtk:gtk+-3.0 desktop-look-adw:libadwaita-1; do
    name=${helper%%:*}
    if [ -e "$BIN/$name" ]; then
        cp "$BIN/$name" "$DIR/"
    elif [ "$ARCH" = "$(uname -m)" ] && pkg-config --exists "${helper#*:}"; then
        "$HELPERS/build.sh" "${name#desktop-look-}" "$DIR" >/dev/null
    else
        echo "No $name (no ${helper#*:} development files): the app draws those controls itself." >&2
    fi
done
# Chromium for writing mail, without what the app doesn't need.
WEB=$(cargo metadata --format-version 1 | grep -o '"manifest_path":"[^"]*/gpui-web/Cargo.toml"' | head -1 | cut -d'"' -f4)
CEF=$(find target/cef/ -type d -name "cef_linux_$ARCH" | sort | tail -1)
[ -n "$CEF" ] || { echo "No Chromium for $ARCH in target/cef: the build puts it there" >&2; exit 1; }
"${WEB%/Cargo.toml}/slim.sh" "$CEF" "$DIR/chromium"
# PDF previews: vendor/pdfium/fetch.sh; without it PDFs open in the system's app.
if [ -e "vendor/pdfium/linux-$ARCH/libpdfium.so" ]; then
    cp -R "vendor/pdfium/linux-$ARCH" "$DIR/pdfium"
else
    echo "No PDFium (vendor/pdfium/fetch.sh): PDFs open in the system's app." >&2
fi
cp LICENSE "$DIR/"
cp packaging/linux/sironamail.desktop "$DIR/share/applications/"
cp -R packaging/linux/hicolor "$DIR/share/icons/"

tar -czf "$DIR.tar.gz" -C target/release "$NAME"
(cd target/release && sha256sum "$NAME.tar.gz" > SHA256SUMS)
echo "$DIR.tar.gz"
cat target/release/SHA256SUMS
