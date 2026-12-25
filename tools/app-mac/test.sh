#!/bin/bash
# Exercise a development bundle from / with a clean environment and system tools on PATH.
set -euo pipefail
app=${1:?Pass the development app path}
# macOS bash 3.2 does not stop on a failed [[ ]], so every check calls this.
fail(){ echo "$1" >&2; exit 1; }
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
cleanup(){
    stop_window
    if [[ -x $bin && -e $profile/host.lock ]];then
        env -i HOME="$root" PATH="$PATH" "$bin" stop "$profile" || return 1
    fi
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
program=$moved/$(plutil -extract BundleProgram raw "$moved/Contents/Library/LaunchAgents/login.plist")
[[ -f $program && -x $program ]] || fail "Login item starts nothing"
[[ -x $moved/Contents/MacOS/speech-helper ]] || fail "Missing speech helper"
for permission in NSMicrophoneUsageDescription NSSpeechRecognitionUsageDescription; do
    reason=$(plutil -extract "$permission" raw "$moved/Contents/Info.plist") && [[ -n $reason ]] || fail "Missing $permission"
done
for exe in "$moved"/Contents/MacOS/* "$moved"/Contents/Resources/postgres/{bin/*,lib/*.dylib}; do
    id=$(otool -D "$exe" | sed 1d)
    otool -L "$exe" | sed 1d | while read -r library _; do
        case $library in
            /usr/lib/*|/System/Library/*|"$id") ;;
            @executable_path/*) [[ -f ${exe%/*}/${library#@executable_path/} ]] || fail "Missing library $library in $exe" ;;
            *) fail "Unexpected library $library in $exe" ;;
        esac
    done
done
window_ready(){
    lsof -an -p "$pid" -U 2>/dev/null | grep -F "$profile/window.sock" >/dev/null
}
env -i HOME="$root" PATH="$PATH" "$bin" &
pid=$!
sleep 2
kill -0 "$pid"
ps -ww -p "$pid" -o command= | grep -F "hyperidle-native --welcome $support" >/dev/null || fail "Missing welcome screen"
[[ ! -e $support ]] || fail "Welcome started a workspace before selection"
stop_window
launch(){
    env -i HOME="$root" PATH="$PATH" "$bin" "$@" &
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
    [[ $(plutil -extract version raw - <<< "$health") == 1.0.0 ]] || fail "Unexpected server version"
    sleep 1
    kill -0 "$pid"
}
launch open "$profile"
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
env -i HOME="$root" PATH="$PATH" "$bin" stop "$profile"
[[ ! -e $profile/connection.json && ! -e $profile/host.sock && ! -e $profile/postgres/postmaster.pid ]] || fail "Stop left the host running"
codesign --verify --deep --strict "$moved"
echo "Relocated app opened twice with one host and stopped cleanly."
