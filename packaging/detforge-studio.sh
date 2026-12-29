#!/bin/sh
# Starts DetForge Studio on this computer only and opens the browser. Ctrl+C stops it.
cd "$(dirname "$0")" || exit 1
SRV=bin/df-server
[ -x "$SRV" ] || SRV=./df-server
exec "$SRV" --port 8787 --open
