#!/usr/bin/env bash
set -euo pipefail

export DF_ALLOWED_HOSTS="*.app.github.dev,*.githubpreview.dev,*.preview.app.github.dev"

if pgrep -x df-server >/dev/null 2>&1 || pgrep -x df-studio >/dev/null 2>&1; then
  echo "DetForge Studio server is already running."
  exit 0
fi

if [ -x ./target/release/df-server ]; then
  nohup ./target/release/df-server --port 7878 </dev/null >/tmp/detforge.log 2>&1 &
elif [ -x ./target/release/df-studio ]; then
  nohup ./target/release/df-studio serve --port 7878 --no-open </dev/null >/tmp/detforge.log 2>&1 &
else
  echo "No DetForge binary found in ./target/release; run 'bash .devcontainer/post-create.sh' first." >&2
  exit 1
fi

for _ in $(seq 1 40); do
  if curl -sf -H "Host: localhost:7878" http://127.0.0.1:7878/api/health >/dev/null 2>&1 \
     || curl -sf -H "Host: localhost:7878" http://127.0.0.1:7878/api/state >/dev/null 2>&1; then
    echo "DetForge Studio server ready on http://127.0.0.1:7878 (log: /tmp/detforge.log)."
    exit 0
  fi
  sleep 0.25
done

echo "DetForge Studio server started in background (log: /tmp/detforge.log)."
