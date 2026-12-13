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
	read -r max 2>/dev/null <"$cgroup/memory.max"
	[[ $max != max ]] || exec /bin/bash -c "$1"
else
	slice=$AWM_JOB_TEST_SLICE
	cgroup=$cgroup/$slice
fi
timeout 2 busctl --user --timeout=1 call org.freedesktop.systemd1 /org/freedesktop/systemd1 \
	org.freedesktop.DBus.Peer Ping >/dev/null 2>&1 || exec /bin/bash -c "$1"

read -r adj </proc/self/oom_score_adj
((adj < 500)) && echo 500 >/proc/self/oom_score_adj 2>/dev/null

id=awm-job-$$-$RANDOM
[[ -d $marks ]] || mkdir -p "$marks" 2>/dev/null
export AWM_JOB_STARTED=$marks/$id.started
child=
signalled=
forward() {
	signalled=1
	systemctl --user kill --signal="$1" "$id.scope" 2>/dev/null || { [[ -n $child ]] && kill -"$1" "$child" 2>/dev/null; }
}
for sig in TERM INT HUP; do trap "forward $sig" "$sig"; done

ooms() { while read -r key n; do [[ $key == oom_kill ]] && echo "$n"; done <"$cgroup/memory.events"; } 2>/dev/null
before=$(ooms)
# In the scope: an OOM kills the whole command, not one of its processes, and env puts back the
# SIGINT and SIGQUIT that bash ignores in a background job.
systemd-run --user --scope --quiet --unit="$id" --slice="$slice" /bin/bash -c '
	: >"$AWM_JOB_STARTED"
	read -r cg </proc/self/cgroup
	echo 1 2>/dev/null >"/sys/fs/cgroup${cg#0::}/memory.oom.group"
	exec env --default-signal=INT,QUIT /bin/bash -c "$1"' awm-job "$1" <&0 &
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

if ((rc > 128)); then
	result=$(systemctl --user show -P Result "$id.scope" 2>/dev/null)
	[[ -n $result && $result != success ]] && systemctl --user reset-failed "$id.scope" 2>/dev/null
fi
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
