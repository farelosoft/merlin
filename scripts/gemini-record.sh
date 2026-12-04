#!/usr/bin/env bash
# Graba respuestas SSE reales de Gemini como fixtures de tests.
# La key sale del llavero (servicio merlin-gemini) y se pasa a curl por stdin:
# no aparece en la línea de comandos, en el historial ni en los archivos.
#
# Uso: scripts/gemini-record.sh <nombre> <cuerpo.json> [modelo]
set -euo pipefail
name="$1"; body="$2"; model="${3:-gemini-4-hydrogen}"
out="crates/merlin-model-gemini/tests/fixtures/${name}.sse"
url="https://generativelanguage.googleapis.com/v1beta/models/${model}:streamGenerateContent?alt=sse"
key="$(security find-generic-password -s merlin-gemini -w)"
printf 'x-goog-api-key: %s\n' "$key" |
  curl -sS --fail-with-body -X POST "$url" -H @- -H 'content-type: application/json' \
    --data-binary @"$body" -o "$out"
unset key
echo "grabado $out ($(wc -c <"$out") bytes)"
