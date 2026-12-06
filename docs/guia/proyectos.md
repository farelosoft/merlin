# Proyectos

merlin recuerda los repos donde trabajas: son sus **proyectos**. Las
sesiones de un repo quedan agrupadas bajo su proyecto, y así el daemon
puede atender varios a la vez (ver [daemon.md](daemon.md)).

## Se registran solos

Al abrir `merlin` dentro de un repo git (o en cualquier carpeta de él), el
repo queda registrado con el nombre de su carpeta y la sesión queda en ese
proyecto. No hay nada que configurar.

Fuera de un repo, la sesión queda suelta, sin proyecto.

## A mano

```sh
merlin project add ~/trabajo/pagos   # registra el repo que contiene esa ruta
merlin project list                  # lista los proyectos
merlin project rm pagos              # lo quita del registro
```

- `add` acepta la raíz del repo o cualquier carpeta dentro de él: siempre
  registra la raíz. Con una ruta que no está en un repo git, falla y lo dice.
- Registrar dos veces el mismo repo no lo duplica: avisa que ya estaba.
- `rm` solo quita el proyecto del registro. **Sus sesiones siguen
  guardadas** y se pueden abrir con `merlin --session <id>`.

## Nombres

El nombre es la carpeta del repo (`~/trabajo/pagos` → `pagos`). Si ya hay
otro proyecto con ese nombre, el nuevo se llama `pagos-2`, `pagos-3`… Un
mismo repo se reconoce por su ruta, no por su nombre.

```text
$ merlin project list
api      /Users/ana/trabajo/api
pagos    /Users/ana/trabajo/pagos
pagos-2  /Users/ana/personal/pagos
```
