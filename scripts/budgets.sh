#!/usr/bin/env bash
# Presupuestos de rendimiento de merlin (docs/mvp-v0.1.md#criterios-de-salida).
# Uso: scripts/budgets.sh <ruta-al-binario-release>
# Requiere hyperfine y jq. Falla (exit 1) si se pasa algún presupuesto.
set -euo pipefail

BIN="${1:?uso: budgets.sh <binario>}"
MAX_BYTES=$((40 * 1024 * 1024))   # binario < 40 MB
MAX_START_MS=50                   # arranque de la CLI < 50 ms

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

exit "$fail"
