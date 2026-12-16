"""A client of Pila's control socket (`test_control.rs`), for the scripts
that drive a sealed Pila with it: scripts/apps and scripts/demo-scenes.
Not installed: they import it from this directory.

`request(path, cmd, ...)` sends one request and gives Pila's answer;
`path()` is the socket of the Pila the script runs in. One
Pila refuses (`ok: false`) raises `Refused`, so a script stops there rather
than failing a later check for another reason; only `quit` may get no
answer (Pila goes)."""

import json
import os
import socket


class Refused(RuntimeError):
    """Pila refused a request, or closed the socket without answering."""


def path():
    """The control socket of the Pila the script runs in: beside its Wayland
    socket."""
    return os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"] + ".control")


def request(path, cmd, **fields):
    """Send `cmd` with `fields` to the control socket at `path`; Pila's answer."""
    fields["cmd"] = cmd
    with socket.socket(socket.AF_UNIX) as sock:
        sock.connect(path)
        sock.sendall(json.dumps(fields).encode() + b"\n")
        data = b""
        while not data.endswith(b"\n"):
            chunk = sock.recv(1 << 20)
            if not chunk:
                break
            data += chunk
    if not data.strip():
        if cmd == "quit":
            return {}
        raise Refused(f"{cmd}: no answer from Pila")
    answer = json.loads(data)
    if not answer.get("ok"):
        raise Refused(f"{cmd}: {answer.get('error')}")
    return answer
