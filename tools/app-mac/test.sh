#!/bin/bash
# Exercise a development bundle from / with a clean environment and system tools on PATH.
set -euo pipefail
app=${1:?Pass the development app path}
# macOS bash 3.2 does not stop on a failed [[ ]], so every check calls this.
fail(){ echo "$1" >&2; exit 1; }
version=$(cd "$(dirname "$0")/../.." && . tools/app-mac/common.sh && app_version)
[[ -n $version ]] || fail "No version in Cargo.toml"
root=$(mktemp -d /tmp/hi-app.XXXXXXXX)
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
moved="$root/Moved HyperIdle.app"
support="$root/Library/Application Support/${2:-HyperIdle Development}"
profile="$support/Local"
bin="$moved/Contents/MacOS/hyperidle"
pid=
stop_window(){
    if [[ -n $pid ]]; then
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
        pid=
    fi
}
# Ids of the running programs of this test's copy of the app, found by the file they run.
running(){
    local file
    for file in "$root"/*.app/Contents/{MacOS/"$1",Helpers/*.app/Contents/MacOS/"$1"}; do
        [[ ! -f $file ]] || lsof -t "$file" 2>/dev/null || :
    done
}
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
cleanup(){
    stop_window
    local one program
    for program in hyperidle-menu hyperidle-native; do
        for one in $(running $program); do kill "$one" 2>/dev/null || :; done
    done
    for one in "$profile" "$support/Local2"; do
        if [[ -x $bin && -e $one/host.lock ]];then
            env -i HOME="$root" PATH="$PATH" HYPERIDLE_NO_DIALOG=1 "$bin" stop "$one" || return 1
        fi
    done
    for one in "$root"/*.app "$root"/*.app/Contents/Helpers/*.app; do
        [[ ! -d $one ]] || "$lsregister" -u "$one" >/dev/null 2>&1 || :
    done
    rm -rf "$root"
}
trap cleanup EXIT
ditto "$app" "$moved"
for manifest in "$(dirname "$0")"/../../plugins/*/plugin.json; do
    [[ -f $manifest ]] || fail "Missing source plugin manifests"
    cmp "$manifest" "$moved/Contents/Resources/plugins/${manifest##*/plugins/}" || fail "Bundled plugin differs from source"
done
cd /
codesign --verify --deep --strict "$moved"
# "Add a folder": without its Rune option the built app has no folder window and only says it cannot.
grep -aFq NSOpenPanel "$moved/Contents/MacOS/hyperidle-native" || fail "The app cannot open the Mac's folder window"
program=$moved/$(plutil -extract BundleProgram raw "$moved/Contents/Library/LaunchAgents/login.plist")
[[ -f $program && -x $program ]] || fail "Login item starts nothing"
menu="$moved/Contents/Helpers/HyperIdle Menu.app"
[[ -x $menu/Contents/MacOS/hyperidle-menu && -s $menu/Contents/Resources/TrayIconTemplate@2x.png ]] || fail "Missing menu bar icon"
[[ $(plutil -extract CFBundleIdentifier raw "$menu/Contents/Info.plist") == "$(plutil -extract CFBundleIdentifier raw "$moved/Contents/Info.plist").menu" ]] || fail "Menu bar icon is not an app of this one"
[[ $(plutil -extract LSUIElement raw "$menu/Contents/Info.plist") == true ]] || fail "Menu bar icon would show in the Dock"
[[ -x $moved/Contents/MacOS/speech-helper ]] || fail "Missing speech helper"
for permission in NSMicrophoneUsageDescription NSSpeechRecognitionUsageDescription; do
    reason=$(plutil -extract "$permission" raw "$moved/Contents/Info.plist") && [[ -n $reason ]] || fail "Missing $permission"
done
for plist in "$moved/Contents/Info.plist" "$menu/Contents/Info.plist"; do
    for key in CFBundleShortVersionString CFBundleVersion; do
        [[ $(plutil -extract $key raw "$plist") == "$version" ]] || fail "$plist does not say $version"
    done
done
# Every program and library the bundle carries, wherever it lies.
find "$moved/Contents" -type f -exec file {} + | sed -n 's/: *Mach-O .*//p' | sed 's/ (for architecture [^)]*)$//' > "$root/machos"
[[ -s $root/machos ]] || fail "Found no programs"
while read -r exe; do
    [[ $(lipo -archs "$exe") == arm64 ]] || fail "Not only for Apple silicon: $exe"
    minos=$(otool -l "$exe" | awk '/LC_BUILD_VERSION/{b=1} b && $1=="minos"{print $2; exit}')
    [[ $minos == 14.0 || (-n $minos && ${minos%%.*} -lt 14) ]] || fail "Needs a newer macOS than 14.0 ($minos): $exe"
    id=$(otool -D "$exe" | sed 1d)
    otool -L "$exe" | sed 1d | while read -r library _; do
        case $library in
            /usr/lib/*|/System/Library/*|"$id") ;;
            @executable_path/*) [[ -f ${exe%/*}/${library#@executable_path/} ]] || fail "Missing library $library in $exe" ;;
            *) fail "Unexpected library $library in $exe" ;;
        esac
    done
done < "$root/machos"
# Waits for what a command says, not for time.
await(){
    local i
    for ((i=0;i<600;i++)); do
        ! "$@" >/dev/null 2>&1 || return 0
        sleep 0.1
    done
    fail "Timed out: $*"
}
count(){ running "$1" | grep -c . || :; }
one(){ [[ $(count "$1") == 1 ]]; }
none(){ [[ $(count "$1") == 0 ]]; }
window_ready(){
    lsof -an -p "$pid" -U 2>/dev/null | grep -F "$profile/window.sock" >/dev/null
}
# A Mac without a workspace starts its first one and shows the first-start page, as the old app
# does.
env -i HOME="$root" PATH="$PATH" HYPERIDLE_NO_DIALOG=1 HYPERIDLE_MENU_TEST=1 "$bin" &
pid=$!
await test -s "$profile/connection.json"
await window_ready
kill -0 "$pid"
ps -ww -p "$pid" -o command= | grep -F "hyperidle-native --welcome $support" >/dev/null || fail "Missing welcome screen"
[[ -f $profile.unstarted ]] || fail "The first workspace is not marked as not set up"
stop_window
env -i HOME="$root" PATH="$PATH" HYPERIDLE_NO_DIALOG=1 "$bin" stop "$profile"
await none hyperidle-menu
# The test hook lets the menu be read and pressed without a permission question.
launch(){
    env -i HOME="$root" PATH="$PATH" HYPERIDLE_NO_DIALOG=1 HYPERIDLE_MENU_TEST=1 "$bin" "$@" &
    pid=$!
    for ((i=0;i<300;i++));do
        kill -0 "$pid"
        [[ -s $profile/connection.json ]] && window_ready && break
        sleep 0.1
    done
    window_ready
    local port
    port=$(plutil -extract port raw "$profile/connection.json")
    local health
    health=$(curl --noproxy '*' -fsS "http://127.0.0.1:$port/api/health")
    [[ $(plutil -extract version raw - <<< "$health") == "$version" ]] || fail "Unexpected server version"
    sleep 1
    kill -0 "$pid"
}
launch open "$profile"
# The programs talk to their database through the app's own library, and no other.
for program in hyperidle-{host,server,runner}; do
    loaded=$(for id in $(running $program); do lsof -a -p "$id" -d txt -Fn | grep 'libpq\.' || :; done | sort -u)
    [[ $loaded == "n$(cd "$moved" && pwd -P)/Contents/Resources/postgres/lib/libpq.5.dylib" ]] || fail "$program loads another database library: $loaded"
done
# Bind only the disposable profile. Read the key through stdin, away from process arguments.
action(){
    printf 'X-API-Key: %s\n' "$(cat "$profile/key")" |
        curl --noproxy '*' -fsS --max-time 10 -H @- -H 'Content-Type: application/json' \
            -d "$2" "http://127.0.0.1:$(plutil -extract port raw "$profile/connection.json")/api/$1"
}
action start '{"name":"Test","company":"Bundle test"}' | plutil -extract threadId raw - >/dev/null
catalog=$(action actions/search_plugins '{}')
for manifest in "$moved"/Contents/Resources/plugins/*/plugin.json; do
    name=$(plutil -extract name raw "$manifest")
    grep -Fq "\"id\":\"$name\"" <<< "$catalog" || fail "Missing bundled plugin $name"
done
cp "$profile/connection.json" "$root/before"
stop_window
# Finder should resume the selected profile even after the app bundle moves.
cp "$profile/workspace-id" "$support/last-workspace"
mv "$moved" "$root/Updated HyperIdle.app"
moved="$root/Updated HyperIdle.app"
bin="$moved/Contents/MacOS/hyperidle"
launch
cmp "$profile/connection.json" "$root/before"
stop_window
env -i HOME="$root" PATH="$PATH" HYPERIDLE_NO_DIALOG=1 "$bin" stop "$profile"
[[ ! -e $profile/connection.json && ! -e $profile/host.sock && ! -e $profile/postgres/postmaster.pid ]] || fail "Stop left the host running"
codesign --verify --deep --strict "$moved"
say(){ printf %s "$1" | nc -U -w 3 "$support/menu-bar.sock"; }
env_run(){ env -i HOME="$root" PATH="$PATH" HYPERIDLE_NO_DIALOG=1 HYPERIDLE_MENU_TEST=1 "$@"; }

# One icon while a workspace runs, with the old words.
none hyperidle-menu || fail "Menu bar icon stayed after the last workspace stopped"
env_run "$bin" start "$profile" >/dev/null
await one hyperidle-menu
await test -S "$support/menu-bar.sock"
say menu > "$root/menu"
diff "$root/menu" - <<'MENU' || fail "Unexpected menu"
tooltip: HyperIdle
template icon: true
HyperIdle is running (disabled)
Open HyperIdle
---
Stop HyperIdle
MENU
# Killed, it comes back with the next start.
kill -9 "$(running hyperidle-menu)"
await none hyperidle-menu
env_run "$bin" start "$profile" >/dev/null
await one hyperidle-menu
# Two workspaces, still one icon.
env_run "$bin" start "$support/Local2" >/dev/null
sleep 1
one hyperidle-menu || fail "Expected one menu bar icon"
env_run "$bin" stop "$support/Local2"
sleep 1
one hyperidle-menu || fail "Menu bar icon left while a workspace runs"
env_run "$bin" start "$support/Local2" >/dev/null
# Open without a window starts the app, which reopens the last workspace.
await test -S "$support/menu-bar.sock"
say open
# Not grep -q: it leaves early, lsof then fails to write, and pipefail takes that for a no.
window_pid(){ local id; id=$(running hyperidle-native) && [[ $(grep -c . <<<"$id") == 1 ]] && lsof -an -p "$id" -U 2>/dev/null | grep -F "$profile/window.sock" >/dev/null && echo "$id"; }
await window_pid
first=$(window_pid)
# Opening again, from the menu, from Finder or by the same workspace, keeps the one window.
say open
env_run open "$moved"
env_run "$bin" open "$profile" 2>"$root/second" || fail "Second opening failed"
[[ ! -s $root/second ]] || fail "Second opening complained"
sleep 2
one hyperidle-native && [[ $(window_pid) == "$first" ]] || fail "Second opening made another window"
# Stop closes the window, stops both workspaces and leaves; the last workspace is kept.
say stop
await none hyperidle-menu
await none hyperidle-native
[[ ! -e $profile/host.sock && ! -e $support/Local2/host.sock && ! -e $profile/postgres/postmaster.pid ]] || fail "Stop left a host running"
cmp "$profile/workspace-id" "$support/last-workspace" || fail "Stop forgot the last workspace"
# A start the old app had a message for goes from the host to the window that shows it.
# HYPERIDLE_NO_DIALOG has it written out in place of a box.
perl -e 'use Fcntl ":flock"; open my $lock, ">>", $ARGV[0] or die; flock $lock, LOCK_EX or die; print "held\n"; STDOUT->flush; sleep 120' \
    "$profile/postgres.lock" > "$root/held" &
holder=$!
await grep -q held "$root/held"
env_run "$bin" open "$profile" >/dev/null 2>"$root/failed" || fail "A failed start was not handed to the window"
grep -Fq 'Database is locked by another process.' "$root/failed" || fail "Missing the locked database message"
grep -Fq 'startup failed' "$profile/logs/server.log" || fail "The failed start is not in the log"
kill "$holder"; wait "$holder" 2>/dev/null || :
codesign --verify --deep --strict "$moved"
if grep -Fq '[desktop] auto-update: checking' "$profile/logs/server.log"; then
    fail "The bundle test must stay offline"
fi
echo "Relocated app opened twice with one host and stopped cleanly. Menu bar icon opened and stopped two workspaces."
