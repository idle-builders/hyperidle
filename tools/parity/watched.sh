#!/bin/bash
# Stay in the child's private group. As long as this watcher lives the group number
# cannot be reused, and a signal to group zero reaches only our own group.
set -eu
[[ $(ps -o pgid= -p "$$") -eq $$ ]] || exit 1
(
	trap '' TERM
	while [[ $(ps -o ppid= -p "$$") -eq $PARITY_PARENT ]]; do sleep 1; done
	kill -TERM 0
	sleep 2
	kill -KILL 0
) </dev/null >/dev/null 2>&1 3>&- 4>&- &
unset PARITY_PARENT

if [[ $1 == --* ]]; then
	# Only the last switch counts. Keep Playwright's list and prevent a 1.5 GB app copy.
	features=MacAppCodeSignClone
	args=()
	for arg in "$@"; do
		case $arg in
			--disable-features=*) features="$features,${arg#*=}" ;;
			*) args+=("$arg") ;;
		esac
	done
	exec "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" "--disable-features=$features" "${args[@]}"
fi
exec "$@"
