#!/bin/bash
# awm-job: Claude Code's CLAUDE_CODE_SHELL_PREFIX. Runs one command ($1) in its own scope under
# awm-jobs.slice, so a command that outgrows the slice dies alone and says why. cch installs this.

slice=awm-jobs.slice
runtime=${XDG_RUNTIME_DIR:-/run/user/$UID}
marks=$runtime/awm-job
cgroup=/sys/fs/cgroup/user.slice/user-$UID.slice/user@$UID.service/awm.slice/$slice

case $1 in *'/bin/cch" hook '*) exec /bin/bash -c "$1" ;; esac
if [[ -z $AWM_JOB_TEST_SLICE ]]; then
	[[ -f ${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/$slice ]] || exec /bin/bash -c "$1"
	[[ $(cat "$cgroup/memory.max" 2>/dev/null) != max ]] || exec /bin/bash -c "$1"
else
	slice=$AWM_JOB_TEST_SLICE
	cgroup=$cgroup/$slice
fi
timeout 2 busctl --user --timeout=1 call org.freedesktop.systemd1 /org/freedesktop/systemd1 \
	org.freedesktop.DBus.Peer Ping >/dev/null 2>&1 || exec /bin/bash -c "$1"

adj=$(cat /proc/self/oom_score_adj)
((adj < 500)) && echo 500 >/proc/self/oom_score_adj 2>/dev/null

id=awm-job-$$-$RANDOM
mkdir -p "$marks" 2>/dev/null
export AWM_JOB_STARTED=$marks/$id.started
child=
signalled=
forward() {
	signalled=1
	systemctl --user kill --signal="$1" "$id.scope" 2>/dev/null || { [[ -n $child ]] && kill -"$1" "$child" 2>/dev/null; }
}
trap 'forward TERM' TERM
trap 'forward INT' INT
trap 'forward HUP' HUP

ooms() { grep -s '^oom_kill ' "$cgroup/memory.events" | cut -d' ' -f2; }
before=$(ooms)
# A background job starts with SIGINT and SIGQUIT ignored; env puts them back for the command.
# The keeper drops OOMPolicy where systemd is older than 253 and refuses it on a scope.
systemd-run --user --scope --quiet --unit="$id" --slice="$slice" @OOM_POLICY@ \
	/bin/bash -c ': >"$AWM_JOB_STARTED"; exec env --default-signal=INT,QUIT /bin/bash -c "$1"' awm-job "$1" <&0 &
child=$!
while :; do
	wait "$child" 2>/dev/null
	rc=$?
	kill -0 "$child" 2>/dev/null || break
done

if ! mv -f "$AWM_JOB_STARTED" "$marks/$id.done" 2>/dev/null; then
	[[ -n $signalled ]] && exit "$rc"
	unset AWM_JOB_STARTED
	exec /bin/bash -c "$1"
fi
((rc == 0)) && exit 0

result=$(systemctl --user show -P Result "$id.scope" 2>/dev/null)
[[ -n $result && $result != success ]] && systemctl --user reset-failed "$id.scope" 2>/dev/null
if [[ -e $marks/$id.pressure ]]; then
	why="thrashed for minutes at"
elif [[ $result == oom-kill || $(ooms) != "$before" ]]; then
	why="passed"
fi
if [[ -n $why ]]; then
	limit=$(numfmt --to=iec "$(cat "$cgroup/memory.max" 2>/dev/null)" 2>/dev/null || echo "its")
	echo "awm-job: killed: this command $why $(hostname -s)'s $limit job memory ($slice)." \
		"Shrink it, stream it, or run it on a bigger node or through outsource." >&2
fi
exit "$rc"
