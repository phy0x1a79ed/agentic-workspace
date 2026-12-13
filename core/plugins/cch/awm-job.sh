#!/bin/bash
# awm-job: Claude Code's CLAUDE_CODE_SHELL_PREFIX. Runs one command ($1) in its own scope under
# awm-jobs.slice, so a command that outgrows the slice dies alone and says why. cch installs this.

slice=awm-jobs.slice
runtime=${XDG_RUNTIME_DIR:-/run/user/$UID}
marks=$runtime/awm-job
cgroup=/sys/fs/cgroup/user.slice/user-$UID.slice/user@$UID.service/$slice

if [[ -z $AWM_JOB_TEST_SLICE ]]; then
	[[ -f ${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/$slice ]] || exec /bin/bash -c "$1"
	[[ $(cat "$cgroup/memory.max" 2>/dev/null) != max ]] || exec /bin/bash -c "$1"
else
	slice=$AWM_JOB_TEST_SLICE
	cgroup=$cgroup/$slice
fi
timeout 2 busctl --user --timeout=1 call org.freedesktop.systemd1 /org/freedesktop/systemd1 \
	org.freedesktop.DBus.Peer Ping >/dev/null 2>&1 || exec /bin/bash -c "$1"

adj=$(($(cat /proc/self/oom_score_adj) + 500))
echo $((adj > 1000 ? 1000 : adj)) >/proc/self/oom_score_adj 2>/dev/null

id=awm-job-$$-$RANDOM
forward() {
	systemctl --user kill --signal="$1" "$id.scope" 2>/dev/null || kill -"$1" "$child" 2>/dev/null
}
trap 'forward TERM' TERM
trap 'forward INT' INT
trap 'forward HUP' HUP

systemd-run --user --scope --quiet --unit="$id" --slice="$slice" -p OOMPolicy=kill \
	/bin/bash -c "$1" <&0 &
child=$!
while :; do
	wait "$child"
	rc=$?
	kill -0 "$child" 2>/dev/null || break
done

mkdir -p "$marks" 2>/dev/null && : >"$marks/$id.done"
((rc == 0)) && exit 0

result=$(systemctl --user show -P Result "$id.scope" 2>/dev/null)
[[ -n $result && $result != success ]] && systemctl --user reset-failed "$id.scope" 2>/dev/null
if [[ -e $marks/$id.pressure ]]; then
	why="thrashed for minutes at"
elif [[ $result == oom-kill ]]; then
	why="passed"
fi
if [[ -n $why ]]; then
	limit=$(numfmt --to=iec "$(cat "$cgroup/memory.max" 2>/dev/null)" 2>/dev/null || echo "its")
	echo "awm-job: killed: this command $why $(hostname -s)'s $limit job memory ($slice)." \
		"Shrink it, stream it, or run it on a bigger node or through outsource." >&2
fi
exit "$rc"
