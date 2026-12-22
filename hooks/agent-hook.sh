#!/usr/bin/env bash
set -euo pipefail

if [[ -n "${RUNEPULSE_SOCK:-}" ]]; then
  SOCK="$RUNEPULSE_SOCK"
elif [[ -n "${XDG_RUNTIME_DIR:-}" ]]; then
  SOCK="${XDG_RUNTIME_DIR}/runepulse.sock"
else
  SOCK="/tmp/runepulse-${USER:-user}.sock"
fi
[[ -S "$SOCK" ]] || exit 0

payload="$(cat)"
python3 - "$SOCK" "$payload" <<'PY' >/dev/null 2>&1 || true
import json, os, socket, sys

sock_path, raw = sys.argv[1], sys.argv[2]
try:
    ev = json.loads(raw)
except Exception:
    sys.exit(0)

tool = (ev.get("tool_name") or ev.get("tool") or "").lower()
inp = ev.get("tool_input") or ev.get("input") or {}
path = inp.get("file_path") or inp.get("path") or inp.get("Path")

if "delete" in tool or "remove" in tool:
    action = "delete"
elif "write" in tool or "create" in tool:
    action = "edit" if (path and os.path.exists(path)) else "create"
elif "edit" in tool or "replace" in tool:
    action = "edit"
elif "read" in tool or "view" in tool:
    action = "read"
elif "bash" in tool or "command" in tool:
    action = "bash_error" if ev.get("is_error") else "bash_ok"
else:
    action = "search"

out = {
    "terminal_id": os.environ.get("HC_TERMINAL_ID"),
    "pane_id": os.environ.get("HERDR_PANE_ID"),
    "session_id": ev.get("session_id"),
    "harness": os.environ.get("RUNEPULSE_HARNESS", "agent"),
    "action": action,
    "path": path,
    "summary": f"{tool} {os.path.basename(path)}" if path else tool,
}

s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(0.05)
s.connect(sock_path)
s.sendall((json.dumps(out) + "\n").encode("utf-8"))
s.close()
PY
