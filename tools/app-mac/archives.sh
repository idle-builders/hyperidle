#!/bin/bash
# Local distribution rehearsal only. No release signing, feeds or upload.
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
app=${1:?Pass a development app}
out=${2:?Pass a new output directory}
id=$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")
[[ $id == com.hyperidle.native.development ]] || { echo "Expected the development app" >&2; exit 1; }
codesign --verify --deep --strict "$app"
mkdir "$out"
out=$(cd "$out" && pwd -P)
scratch=$(mktemp -d "$out/work.XXXXXXXX")
mount=$scratch/mounted
cleanup(){
    if mount | grep -F " on $mount (" >/dev/null; then
        # Our read-only image has nothing to flush, so a busy file must not keep it mounted.
        hdiutil detach "$mount" || hdiutil detach -force "$mount" || return 1
    fi
    rm -rf "$scratch"
    rmdir "$out" 2>/dev/null || :
}
trap cleanup EXIT
name='HyperIdle Development'
smoke="$(dirname "$0")/test.sh"
mkdir "$scratch/volume" "$mount"
ditto "$app" "$scratch/volume/$name.app"
ln -s /Applications "$scratch/volume/Applications"
ditto -c -k --keepParent "$scratch/volume/$name.app" "$scratch/$name.zip"
ditto -xk "$scratch/$name.zip" "$scratch/unpacked"
"$smoke" "$scratch/unpacked/$name.app"
hdiutil create -quiet -fs HFS+ -format UDZO -volname "$name" -srcfolder "$scratch/volume" "$scratch/$name.dmg"
hdiutil verify "$scratch/$name.dmg"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$scratch/$name.dmg"
"$smoke" "$mount/$name.app"
hdiutil detach "$mount"
mv "$scratch/$name.zip" "$scratch/$name.dmg" "$out/"
(cd "$out" && shasum -a 256 "$name.zip" "$name.dmg" > SHA256SUMS)
