#!/bin/bash
# Makes the disk image: the app, a link to Applications, the volume's icon and the old window.
# Usage: make.sh <app> <volume title> <new dmg> <empty scratch folder>
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
app=$1 title=$2 dmg=$3 scratch=$4
here=$(cd "$(dirname "$0")" && pwd -P)
volume=$scratch/volume
mount=$scratch/mounted
mkdir "$volume" "$mount"
ditto "$app" "$volume/$(basename "$app")"
ln -s /Applications "$volume/Applications"
cp "$here/background.tiff" "$volume/.background.tiff"
cp "$app/Contents/Resources/icon.icns" "$volume/.VolumeIcon.icns"
hdiutil create -quiet -fs HFS+ -format UDRW -volname "$title" -srcfolder "$volume" "$scratch/writable.dmg"
trap 'if mount | grep -F " on $mount (" >/dev/null; then hdiutil detach -quiet "$mount" || hdiutil detach -force "$mount"; fi' EXIT
hdiutil attach -quiet -nobrowse -noautoopen -mountpoint "$mount" "$scratch/writable.dmg"
perl "$here/layout.pl" "$mount" "$(basename "$app")" "$title" > "$mount/.DS_Store"
# Shows the volume's own icon.
xcrun SetFile -a C "$mount"
rm -rf "$mount/.fseventsd"
hdiutil detach -quiet "$mount"
hdiutil convert -quiet "$scratch/writable.dmg" -format ULMO -o "$dmg"
rm -rf "$volume" "$mount" "$scratch/writable.dmg"
