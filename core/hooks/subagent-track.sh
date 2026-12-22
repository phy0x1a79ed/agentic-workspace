#!/usr/bin/env bash
# Track a session's background subagents for the ExitPlanMode gate.
# start/stop keep one marker per agent id. check counts markers whose transcript
# moved within STALE_MIN minutes, so an agent killed without SubagentStop stops counting.
STALE_MIN=15
in=$(cat)
sid=$(printf '%s' "$in" | jq -r '.session_id // "unknown"')
aid=$(printf '%s' "$in" | jq -r '.agent_id // empty')
dir=~/.claude/hook-state/subagents/$sid
case "$1" in
start) [ -n "$aid" ] && mkdir -p "$dir" && touch "$dir/$aid" ;;
stop)  [ -n "$aid" ] && rm -f "$dir/$aid" ;;
check)
    n=0
    for m in "$dir"/*; do
        [ -e "$m" ] || continue
        a=$(basename "$m")
        t=$(ls ~/.claude/projects/*/"$sid"/subagents/agent-"$a".jsonl 2>/dev/null | head -1)
        if [ -n "$t" ] && [ -n "$(find "$t" -mmin -"$STALE_MIN" 2>/dev/null)" ]; then n=$((n+1))
        elif [ -z "$t" ] && [ -n "$(find "$m" -mmin -"$STALE_MIN" 2>/dev/null)" ]; then n=$((n+1))
        else rm -f "$m"; fi
    done
    [ "$n" -gt 0 ] && jq -n --arg n "$n" '{hookSpecificOutput:{hookEventName:"PreToolUse",permissionDecision:"deny",permissionDecisionReason:("Wait: "+$n+" subagent(s) are still running in the background. Let them finish (check Monitor/TaskOutput) before submitting the plan.")}}'
    ;;
esac
exit 0
