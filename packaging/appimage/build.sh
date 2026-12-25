#!/usr/bin/env bash
set -euo pipefail
umask 022
cd "$(dirname "$0")/../.."
inputs=$(realpath "${1:?Usage: build.sh APPIMAGE_INPUTS OUTPUT_DIR}")
out=$(realpath -m "${2:?Specify an output directory}")
manifest="$inputs/source/Cargo.toml"
version=$(cargo metadata --format-version 1 --locked --no-deps --manifest-path "$manifest" |
    jq -er '.packages[] | select(.name == "radar") | .version')
if [[ -n ${GITHUB_REF_NAME:-} && "$GITHUB_REF_NAME" != "v$version" ]]; then
    echo "Tag $GITHUB_REF_NAME does not match Cargo version v$version." >&2
    exit 1
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/AppDir"
host="$app/usr/lib/radar/browser"
cef="$work/cef"
mkdir -p "$host" "$cef" "$app/usr/bin" "$app/usr/share/radar" "$out"

cargo build --locked --release -p radar --manifest-path "$manifest" \
    --target-dir "${CARGO_TARGET_DIR:-target/appimage}"
install -s "${CARGO_TARGET_DIR:-target/appimage}/release/radar" "$app/usr/bin/radar"

tar -xf "$inputs/cef.tar.bz2" -C "$cef" --strip-components=1
cmake -G Ninja -S "$cef" -B "$work/wrapper" -DCMAKE_BUILD_TYPE=Release
cmake --build "$work/wrapper" --target libcef_dll_wrapper
"${CXX:-c++}" -std=c++20 -O2 -I"$cef" browser/host.cc \
    "$work/wrapper/libcef_dll_wrapper/libcef_dll_wrapper.a" -L"$cef/Release" \
    -Wl,-rpath,\$ORIGIN -lcef -lpng -pthread -ldl -o "$host/radar-browser"
cp -a "$cef/Release/." "$host/"
strip --strip-unneeded "$host/radar-browser" "$host/chrome-sandbox" "$host/"*.so "$host/"*.so.*
install -m644 -t "$host" "$cef/Resources/"*.pak "$cef/Resources/icudtl.dat"
install -Dm644 -t "$host/locales" "$cef/Resources/locales/en-US.pak"
install -Dm644 -t "$app/usr/share/licenses/radar/cef" "$cef/LICENSE.txt" "$cef/CREDITS.html"
cp -r docs/licenses/. "$app/usr/share/licenses/radar/"
install -m644 packaging/appimage/runtime-LICENSE.txt "$app/usr/share/licenses/radar/AppImage-runtime.txt"
install -Dm644 -t "$app/usr/share/radar/dictionaries" "$inputs/dictionaries/"*
install -Dm644 "$inputs/radar.desktop" "$app/usr/share/applications/radar.desktop"
echo "X-AppImage-Version=$version" >> "$app/usr/share/applications/radar.desktop"
install -Dm644 "$inputs/radar.png" "$app/usr/share/pixmaps/radar.png"
ln -s usr/share/applications/radar.desktop "$app/radar.desktop"
ln -s usr/share/pixmaps/radar.png "$app/radar.png"
ln -s radar.png "$app/.DirIcon"
install -Dm644 packaging/appimage/radar-browser.apparmor "$app/usr/share/radar/apparmor/radar-browser"
install packaging/appimage/AppRun "$app/AppRun"

chmod -R go-w "$app"

mksquashfs "$app" "$work/payload" -noappend -all-root -comp zstd -no-progress
name="Radar-$version-x86_64.AppImage"
cd "$out"
cat "$inputs/runtime" "$work/payload" > "$name"
repo=${GITHUB_REPOSITORY:-reimeri/radar}
update_info="gh-releases-zsync|${repo%/*}|${repo#*/}|latest|Radar-*-x86_64.AppImage.zsync"
read -r size offset < <(LC_ALL=C objdump -h -j .upd_info "$inputs/runtime" | awk '$2 == ".upd_info" { print $3, $6 }')
if (( ${#update_info} >= 16#$size )); then
    echo "Update information does not fit the AppImage runtime." >&2
    exit 1
fi
printf '%s\0' "$update_info" | dd of="$name" bs=1 seek="$((16#$offset))" conv=notrunc status=none
chmod +x "$name"
zsyncmake -u "https://github.com/$repo/releases/download/v$version/$name" -o "$name.zsync" "$name"
sha256sum "$name" > "$name.sha256"
