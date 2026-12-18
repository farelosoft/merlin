#!/usr/bin/env python3
"""Deja refinadas una o más HU (ADR-0023 §0) sin pasar el cuerpo por el modelo.

Uso:
    scripts/refinar-hu.py lote.json [--dry-run]

`lote.json`:
    {
      "por": "fabio",                 # quien aprobó los criterios
      "fecha": "2026-12-18",          # opcional; por defecto, hoy
      "hu": {
        "244": {
          "decisiones": ["…", "…"],   # opcional
          "criterios": ["…", "…"]     # se numeran C1, C2…
        }
      }
    }

Por cada HU lee el cuerpo actual con `gh`, arma el nuevo y lo sube:
historia de usuario (lo que está antes del primer `## `), decisiones,
criterios, el texto original en `<details>` y la marca
`<!-- merlin:criterios-acordados por=… fecha=… hash=… -->`. Si la HU ya
estaba refinada, el original es el que ya guardaba (no se anida). Agrega la
etiqueta `refinada` y la pasa a *Lista* en el Project.

Imprime una línea por HU. Solo usa la biblioteca estándar y `gh`.
"""

import argparse
import datetime
import hashlib
import json
import re
import subprocess
import sys

MARK = re.compile(r"<!-- merlin:criterios-acordados [^>]*-->")
DETAILS = re.compile(
    r"<details><summary>Texto original, antes del refinamiento</summary>\n\n(.*?)\n\n</details>",
    re.S,
)
LABEL = "refinada"


def gh(*args, stdin=None):
    out = subprocess.run(
        ["gh", *args], input=stdin, capture_output=True, text=True, check=False
    )
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip() or f"gh {' '.join(args)} falló")
    return out.stdout


def norm(s):
    """La sección como la compara el hash: líneas recortadas, finales `\\n`."""
    return "\n".join(l.strip() for l in s.replace("\r\n", "\n").strip().split("\n"))


def section(criterios):
    return "\n".join(f"- [ ] C{i}. {c}" for i, c in enumerate(criterios, 1))


def build(current, decisiones, criterios, por, fecha):
    """El cuerpo refinado y el hash de su sección de criterios."""
    kept = DETAILS.search(current)
    original = kept.group(1).strip() if kept else current.strip()
    original = MARK.sub("", original).strip()
    head = current.split("\n## ")[0].strip()
    sec = section(criterios)
    digest = hashlib.sha256(norm(sec).encode()).hexdigest()[:16]
    parts = [head]
    if decisiones:
        parts.append(
            "## Decisiones del refinamiento\n\n" + "\n".join(f"- {d}" for d in decisiones)
        )
    parts.append(f"## Criterios de aceptación\n\n{sec}")
    parts.append(
        "<details><summary>Texto original, antes del refinamiento</summary>\n\n"
        f"{original}\n\n</details>"
    )
    parts.append(f"<!-- merlin:criterios-acordados por={por} fecha={fecha} hash={digest} -->")
    return "\n\n".join(parts) + "\n", digest


def to_lista(repo, number, owner, project):
    """Pasa la HU a *Lista*. Devuelve un aviso si no pudo."""
    try:
        pid = json.loads(gh("project", "view", str(project), "--owner", owner, "--format", "json"))["id"]
        fields = json.loads(
            gh("project", "field-list", str(project), "--owner", owner, "--format", "json")
        )["fields"]
        status = next(f for f in fields if f["name"] == "Status")
        lista = next(o for o in status["options"] if o["name"] == "Lista")
        item = json.loads(
            gh(
                "project", "item-add", str(project), "--owner", owner,
                "--url", f"https://github.com/{repo}/issues/{number}", "--format", "json",
            )
        )["id"]
        gh(
            "project", "item-edit", "--id", item, "--project-id", pid,
            "--field-id", status["id"], "--single-select-option-id", lista["id"],
        )
        return None
    except (RuntimeError, StopIteration, KeyError, json.JSONDecodeError) as e:
        return f"sin pasar a Lista ({e})"


def main():
    p = argparse.ArgumentParser(description="Deja refinadas HU (ADR-0023 §0) sin pasar el cuerpo por el modelo.")
    p.add_argument("lote", help="JSON con por, fecha y hu")
    p.add_argument("--repo", default="farelosoft/merlin")
    p.add_argument("--owner", default="farelosoft", help="dueño del Project")
    p.add_argument("--project", type=int, default=1, help="número del Project")
    p.add_argument("--dry-run", action="store_true", help="imprime los cuerpos y no sube nada")
    a = p.parse_args()

    with open(a.lote, encoding="utf-8") as f:
        lote = json.load(f)
    por = lote["por"]
    fecha = lote.get("fecha") or datetime.date.today().isoformat()
    failed = 0
    for number, hu in lote["hu"].items():
        try:
            current = json.loads(gh("issue", "view", number, "-R", a.repo, "--json", "body"))["body"]
            body, digest = build(current, hu.get("decisiones", []), hu["criterios"], por, fecha)
            if a.dry_run:
                print(f"--- #{number} (hash {digest})\n{body}")
                continue
            gh("issue", "edit", number, "-R", a.repo, "--body-file", "-", "--add-label", LABEL, stdin=body)
            warn = to_lista(a.repo, number, a.owner, a.project)
            print(f"#{number} refinada (hash {digest})" + (f"; {warn}" if warn else ""))
        except (RuntimeError, KeyError, json.JSONDecodeError) as e:
            failed += 1
            print(f"#{number} sin refinar: {e}", file=sys.stderr)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
