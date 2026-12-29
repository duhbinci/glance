#!/usr/bin/env bash
# Claude Code status line wrapper: saves the plan usage Claude Code hands to the status line, then runs the
# status line command you had before. Use it as the statusLine command in ~/.claude/settings.json:
#   bash /path/to/claude-usage-tap.sh bash ~/.claude/statusline-command.sh
# Reads stdin once and writes ONLY {"fiveHour": {"pct", "resetsAt"} | null, "sevenDay": {...} | null, "at"} (percent
# 0-100, reset and write times in Unix milliseconds) to $CLAUDE_USAGE_FILE, by default
# ~/.local/state/glance/claude-usage.json, or %LOCALAPPDATA%\Glance\claude-usage.json in Git Bash on Windows,
# atomically, and only when the input has rate_limits (a missing value never overwrites good data). Nothing else
# from the input is kept and no token is read. The same stdin goes to the original command, whose output is printed;
# with no original command nothing is printed. A failure here never fails the status line.
# Needs jq or python3 to write the file; with neither it only passes the input on.

input=$(cat 2>/dev/null) || input=
file=$HOME/.local/state/glance/claude-usage.json
[ -n "${LOCALAPPDATA:-}" ] && file=${LOCALAPPDATA//\\//}/Glance/claude-usage.json
file=${CLAUDE_USAGE_FILE:-$file}

# one window: only with both numbers present
JQ='def win: if type == "object" and (.used_percentage | type) == "number" and (.resets_at | type) == "number"
        then {pct: .used_percentage, resetsAt: (.resets_at * 1000 | floor)} else null end;
    .rate_limits | select(type == "object")
    | {fiveHour: (.five_hour | win), sevenDay: (.seven_day | win)}
    | select(.fiveHour != null or .sevenDay != null)
    | . + {at: (now * 1000 | floor)}'

PY='import json, sys, time
def win(w):
    if isinstance(w, dict):
        p, r = w.get("used_percentage"), w.get("resets_at")
        if all(isinstance(v, (int, float)) and not isinstance(v, bool) for v in (p, r)):
            return {"pct": p, "resetsAt": int(r * 1000)}
r = json.load(sys.stdin).get("rate_limits")
if isinstance(r, dict):
    out = {"fiveHour": win(r.get("five_hour")), "sevenDay": win(r.get("seven_day"))}
    if out["fiveHour"] or out["sevenDay"]:
        out["at"] = int(time.time() * 1000)
        print(json.dumps(out, separators=(",", ":")))'

save() {
    local out tmp
    if command -v jq >/dev/null 2>&1; then
        out=$(printf '%s' "$input" | jq -c "$JQ") || return 0
    elif command -v python3 >/dev/null 2>&1; then
        out=$(printf '%s' "$input" | python3 -c "$PY") || return 0
    else
        return 0
    fi
    [ -n "$out" ] || return 0
    mkdir -p "$(dirname "$file")" || return 0
    tmp="$file.$$.tmp"
    if printf '%s\n' "$out" >"$tmp"; then
        mv -f "$tmp" "$file" || rm -f "$tmp"
    else
        rm -f "$tmp"
    fi
}

save 2>/dev/null || true

if [ "$#" -gt 0 ]; then
    exec "$@" <<<"$input"
fi
exit 0
