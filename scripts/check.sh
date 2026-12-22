#!/usr/bin/env bash
# Validación local: lo mismo que el job de Linux del CI (fmt, clippy, tests).
# Uso: scripts/check.sh            todo
#      scripts/check.sh --if-rust  solo si la rama toca Rust respecto a main
#                                  (lo usa el hook pre-push)
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

if [ "${1:-}" = "--if-rust" ]; then
  base=$(git merge-base HEAD origin/main 2>/dev/null || echo "")
  if [ -n "$base" ] && ! git diff --name-only "$base" HEAD \
      | grep -qE '\.rs$|(^|/)Cargo\.(toml|lock)$|^rust-toolchain\.toml$|^clippy\.toml$'; then
    echo "check: la rama no toca Rust; nada que validar"
    exit 0
  fi
fi

# Desde un hook (pre-push), git exporta GIT_DIR y compañía; en un worktree
# apunta al repo real. Los tests que crean repos temporales los heredarían
# y harían commits, ramas y `core.bare` en el repo de verdad.
# shellcheck disable=SC2046
unset $(git rev-parse --local-env-vars)

step() { printf '\n== %s\n' "$*"; "$@"; }
step cargo fmt --all --check
step cargo clippy --workspace --all-targets --quiet -- -D warnings
step cargo test --workspace --quiet
# Apagada por defecto: sin esto nadie la compila.
step cargo clippy -p merlin-models --features claude-cli --all-targets --quiet -- -D warnings
step cargo test -p merlin-models --features claude-cli --quiet
echo
echo "check: todo en verde"
