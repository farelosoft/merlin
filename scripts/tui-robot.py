#!/usr/bin/env python3
"""Robot de pty para manejar la TUI de merlin sin una persona (corridas de
#169 y pruebas a mano). Requiere `pexpect` y `pyte`.

    tui-robot.py start DIR -- merlin [args]   # en segundo plano: corre y vuelca la pantalla
    tui-robot.py send enter | esc | ctrl-s | text '#1' | ...
    tui-robot.py screen [--left 100]          # la pantalla actual
    tui-robot.py wait REGEX [--timeout 600] [--stall 120]

Las teclas van por nombre o como `text`, nunca como escapes que la shell
pueda reinterpretar (el `echo` de zsh convierte `\\r` en un retorno real).
`wait` termina con 0 al ver REGEX, 1 por timeout y 3 si la pantalla no
cambió en `--stall` segundos (algo se trabó: mira la pantalla).
Estado en $MERLIN_ROBOT_DIR (por defecto /tmp/merlin-robot-$USER).
"""
import argparse, json, os, re, select, sys, time

DIR = os.environ.get("MERLIN_ROBOT_DIR", f"/tmp/merlin-robot-{os.environ.get('USER', 'x')}")
FIFO, SCREEN, LOG = (os.path.join(DIR, n) for n in ("in", "screen.txt", "robot.log"))
KEYS = {
    "enter": "\r", "esc": "\x1b", "tab": "\t", "backspace": "\x7f",
    "up": "\x1b[A", "down": "\x1b[B", "right": "\x1b[C", "left": "\x1b[D",
}
KEYS.update({f"ctrl-{c}": chr(ord(c) - 96) for c in "abcdefghijklmnopqrstuvwxyz"})


def start(cwd, argv, cols, rows):
    import pexpect, pyte

    os.makedirs(DIR, exist_ok=True)
    if not os.path.exists(FIFO):
        os.mkfifo(FIFO)
    screen = pyte.Screen(cols, rows)
    stream = pyte.ByteStream(screen)
    env = dict(os.environ, TERM="xterm-256color")
    child = pexpect.spawn(argv[0], argv[1:], cwd=cwd, env=env, dimensions=(rows, cols))
    # O_RDWR: la fifo no da EOF cuando un `send` cierra su extremo.
    fd = os.open(FIFO, os.O_RDWR | os.O_NONBLOCK)
    pending, last = b"", 0.0
    with open(LOG, "a") as log:
        while child.isalive():
            try:
                stream.feed(child.read_nonblocking(65536, timeout=0.2))
            except pexpect.TIMEOUT:
                pass
            except pexpect.EOF:
                break
            if select.select([fd], [], [], 0)[0]:
                pending += os.read(fd, 65536)
                *msgs, pending = pending.split(b"\n")
                for m in msgs:
                    keys = json.loads(m)  # cada envío llega como JSON: sin reinterpretar
                    log.write(f"{time.strftime('%H:%M:%S')} > {keys!r}\n")
                    log.flush()
                    child.send(keys)
                    time.sleep(0.15)
            if time.time() - last > 0.5:
                dump("\n".join(screen.display))
                last = time.time()
    dump("\n".join(screen.display) + "\n[robot] el proceso terminó\n")


def dump(text):
    tmp = SCREEN + ".tmp"
    with open(tmp, "w") as f:
        f.write(text)
    os.replace(tmp, SCREEN)


def send(items):
    out, i = [], 0
    while i < len(items):
        it = items[i]
        if it == "text":
            out.append(items[i + 1])
            i += 2
            continue
        if it not in KEYS:
            sys.exit(f"tecla desconocida: {it!r} (usa `text` para escribir)")
        out.append(KEYS[it])
        i += 1
    with open(FIFO, "w") as f:
        for k in out:
            f.write(json.dumps(k) + "\n")


def read_screen(left=None):
    with open(SCREEN) as f:
        lines = f.read().splitlines()
    if left:
        lines = [l[:left] for l in lines]
    return "\n".join(l.rstrip() for l in lines if l.strip())


def wait(pattern, timeout, stall):
    rx, t0 = re.compile(pattern), time.time()
    prev, changed = None, time.time()
    while time.time() - t0 < timeout:
        cur = read_screen()
        if rx.search(cur):
            print(cur)
            return 0
        if cur != prev:
            prev, changed = cur, time.time()
        elif time.time() - changed > stall:
            print(cur)
            print(f"[robot] la pantalla no cambia hace {stall} s", file=sys.stderr)
            return 3
        time.sleep(1)
    print(read_screen())
    print(f"[robot] {timeout} s sin ver /{pattern}/", file=sys.stderr)
    return 1


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("start")
    s.add_argument("cwd")
    s.add_argument("argv", nargs=argparse.REMAINDER)
    s.add_argument("--cols", type=int, default=140)
    s.add_argument("--rows", type=int, default=45)
    sub.add_parser("send").add_argument("items", nargs="+")
    sc = sub.add_parser("screen")
    sc.add_argument("--left", type=int)
    w = sub.add_parser("wait")
    w.add_argument("pattern")
    w.add_argument("--timeout", type=float, default=600)
    w.add_argument("--stall", type=float, default=120)
    a = p.parse_args()
    if a.cmd == "start":
        argv = a.argv[1:] if a.argv[:1] == ["--"] else a.argv
        start(a.cwd, argv, a.cols, a.rows)
    elif a.cmd == "send":
        send(a.items)
    elif a.cmd == "screen":
        print(read_screen(a.left))
    else:
        sys.exit(wait(a.pattern, a.timeout, a.stall))


if __name__ == "__main__":
    main()
