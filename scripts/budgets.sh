#!/usr/bin/env bash
# Presupuestos de rendimiento de merlin (docs/mvp-v0.1.md#criterios-de-salida).
# Uso: scripts/budgets.sh <binario merlin> [<binario merlind>]
# Con merlind mide además la RAM del daemon en idle (< 50 MB) y la conexión a
# un daemon vivo (< 50 ms).
# Requiere hyperfine y jq. Falla (exit 1) si se pasa algún presupuesto.
set -euo pipefail

BIN="${1:?uso: budgets.sh <binario>}"
MAX_BYTES=$((40 * 1024 * 1024))   # binario < 40 MB
MAX_START_MS=50                   # arranque de la CLI < 50 ms
MAX_RSS_KB=$((50 * 1024))         # daemon idle < 50 MB RSS

fail=0

size=$(wc -c <"$BIN" | tr -d ' ')
printf 'binario: %s bytes (presupuesto %s)\n' "$size" "$MAX_BYTES"
if [ "$size" -ge "$MAX_BYTES" ]; then
  echo "FALLA: el binario pasa de 40 MB" >&2
  fail=1
fi

out=$(mktemp)
trap 'rm -f "$out"' EXIT
hyperfine --warmup 5 --runs 50 -N --export-json "$out" "$BIN --version" >/dev/null
# Tiempos en segundos; compatible con el JSON de hyperfine 1.x (`times`) y 2.x (`measurements`).
TIMES='.results[0] | if has("times") then .times
  else [.measurements[].time_wall_clock
        | .value * ({"second": 1, "millisecond": 0.001, "microsecond": 0.000001}[.unit] // 1)]
  end'
# p95 en vez de la media: el presupuesto es para el caso malo, no el promedio.
p95_ms=$(jq "$TIMES | sort | .[(length * 0.95 | floor)] * 1000" "$out")
mean_ms=$(jq "$TIMES | add / length * 1000" "$out")
printf 'arranque: media %.2f ms, p95 %.2f ms (presupuesto %s ms)\n' "$mean_ms" "$p95_ms" "$MAX_START_MS"
if jq -e --argjson max "$MAX_START_MS" --argjson p95 "$p95_ms" -n '$p95 >= $max' >/dev/null; then
  echo "FALLA: el arranque pasa de ${MAX_START_MS} ms (p95)" >&2
  fail=1
fi

DAEMON="${2:-}"
if [ -n "$DAEMON" ]; then
  home=$(mktemp -d)
  trap 'rm -f "$out"; [ -f "$home/merlind.lock" ] && kill "$(cat "$home/merlind.lock")" 2>/dev/null; rm -rf "$home"' EXIT
  # `merlin sessions` levanta el daemon (autoarranque) y le habla por el socket.
  MERLIN_HOME="$home" MERLIN_DAEMON="$DAEMON" "$BIN" sessions >/dev/null
  MERLIN_HOME="$home" hyperfine --warmup 5 --runs 50 -N --export-json "$out" "$BIN sessions" >/dev/null
  p95_ms=$(jq "$TIMES | sort | .[(length * 0.95 | floor)] * 1000" "$out")
  printf 'conexión a daemon vivo: p95 %.2f ms (presupuesto %s ms)\n' "$p95_ms" "$MAX_START_MS"
  if jq -e --argjson max "$MAX_START_MS" --argjson p95 "$p95_ms" -n '$p95 >= $max' >/dev/null; then
    echo "FALLA: conectar al daemon pasa de ${MAX_START_MS} ms (p95)" >&2
    fail=1
  fi
  sleep 2
  rss=$(ps -o rss= -p "$(cat "$home/merlind.lock")" | tr -d ' ')
  printf 'daemon idle: %s KB RSS (presupuesto %s KB)\n' "$rss" "$MAX_RSS_KB"
  if [ "$rss" -ge "$MAX_RSS_KB" ]; then
    echo "FALLA: el daemon en idle pasa de 50 MB" >&2
    fail=1
  fi
fi

exit "$fail"
