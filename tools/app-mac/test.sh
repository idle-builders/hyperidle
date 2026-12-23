#!/bin/bash
# Exercise a development bundle without the checkout, external programs or inherited configuration.
set -euo pipefail
app=${1:?Pass the development app path}
root=$(mktemp -d /tmp/hi-app.XXXXXXXX)
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
moved="$root/Moved HyperIdle.app"
profile="$root/Library/Application Support/HyperIdle Development"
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
cd /
codesign --verify --deep --strict "$moved"
[[ -x $moved/Contents/MacOS/speech-helper ]] || { echo "Missing speech helper" >&2; exit 1; }
for permission in NSMicrophoneUsageDescription NSSpeechRecognitionUsageDescription; do
    [[ -n $(plutil -extract "$permission" raw "$moved/Contents/Info.plist") ]]
done
window_ready(){
    lsof -an -p "$pid" -U 2>/dev/null | grep -F "$profile/window.sock" >/dev/null
}
launch(){
    env -i HOME="$root" PATH="$PATH" "$bin" &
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
    [[ $(plutil -extract version raw - <<< "$health") == 1.0.0 ]]
    sleep 1
    kill -0 "$pid"
}
launch
cp "$profile/connection.json" "$root/before"
stop_window
launch
cmp "$profile/connection.json" "$root/before"
stop_window
env -i HOME="$root" PATH="$PATH" "$bin" stop "$profile"
[[ ! -e $profile/connection.json && ! -e $profile/host.sock && ! -e $profile/postgres/postmaster.pid ]]
codesign --verify --deep --strict "$moved"
echo "Relocated app opened twice with one host and stopped cleanly."
