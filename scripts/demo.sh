#!/usr/bin/env bash
# Run the real binary against the emulator and print a transcript.
set -u
cd "$(dirname "$0")/.."
BIN=./target/release/obdbench

start() { python3 scripts/emulate.py > /tmp/emulator.path & echo $! ; }
stop() { kill "$1" 2>/dev/null; wait "$1" 2>/dev/null; }

run() {
  local title=$1; shift
  local pid; pid=$(start)
  local port; for _ in $(seq 50); do [ -s /tmp/emulator.path ] && break; sleep 0.05; done
  port=$(cat /tmp/emulator.path)
  echo "\$ obdbench $*"
  "$BIN" "$@" --port "$port"
  echo
  stop "$pid"
  rm -f /tmp/emulator.path
}

run info info
run codes codes
run live live --pids rpm,speed,coolant,voltage --seconds 2
run arabic codes --lang ar
run clear clear

# Record a session, then read it back with no adapter attached.
pid=$(start)
for _ in $(seq 50); do [ -s /tmp/emulator.path ] && break; sleep 0.05; done
port=$(cat /tmp/emulator.path)
echo "\$ obdbench codes --record /tmp/session.jsonl"
"$BIN" codes --port "$port" --record /tmp/session.jsonl > /dev/null
stop "$pid"; rm -f /tmp/emulator.path
echo "recording has $(wc -l < /tmp/session.jsonl) command/reply pairs"
echo
echo "\$ obdbench replay --file /tmp/session.jsonl"
"$BIN" replay --file /tmp/session.jsonl
echo
