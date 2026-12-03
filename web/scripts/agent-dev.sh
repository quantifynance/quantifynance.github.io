#!/bin/sh
# Local dev with the agent already connected: starts vite (unless running), the bridge with a
# fresh token, and opens the page at #agent=<token>. Prints the token for the agent's calls.
#   web/scripts/agent-dev.sh [vite port, default 5193] [bridge port, default 8777]
set -e
cd "$(dirname "$0")/.."
VITE=${1:-5193} BRIDGE=${2:-8777}
ORIGIN=http://localhost:$VITE
lsof -iTCP:"$VITE" -sTCP:LISTEN >/dev/null || { nohup npx vite --port "$VITE" --strictPort >/tmp/quantifynance-vite.log 2>&1 & }
TOKEN=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
nohup python3 public/bridge.py --token "$TOKEN" --origin "$ORIGIN" --port "$BRIDGE" >/tmp/quantifynance-bridge.log 2>&1 &
until curl -s "$ORIGIN" >/dev/null; do sleep 0.5; done
Q=$([ "$BRIDGE" = 8777 ] || echo "?port=$BRIDGE")
open -a "Google Chrome" "$ORIGIN/$Q#agent=$TOKEN" 2>/dev/null || open "$ORIGIN/$Q#agent=$TOKEN"
echo "token $TOKEN  bridge http://127.0.0.1:$BRIDGE  page $ORIGIN"
