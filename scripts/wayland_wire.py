"""A minimal Wayland client's wire, standard library only, for the scripts
that speak a protocol of Pila's themselves: scripts/capture-stream,
scripts/toplevel-action and scripts/workspace-action (pila-check's helpers,
installed beside it in share/pila/check), scripts/demo-record and
scripts/sandbox-socket. They import it from their own directory.

`Connection` holds the socket and hands out object ids, binds globals
(`bind_globals`) and starts a capture of the first output
(`capture_first_output`), and makes shared-memory buffers
(`shm_buffers`); `string` and `read_string` write and read a
Wayland string. A protocol error, or the
compositor closing the connection while a script waits for an event, ends
the script with a message naming it (exit status 1)."""

import mmap
import os
import socket
import struct
import sys
import tempfile
import time

DISPLAY = 1


def fail(message):
    """End the script with `message`, after its name."""
    sys.exit(f"{os.path.basename(sys.argv[0])}: {message}")


def string(text):
    """`text` as a Wayland string argument: its length, the bytes with a NUL,
    padded to 32 bits."""
    data = text.encode() + b"\0"
    pad = (4 - len(data) % 4) % 4
    return struct.pack("<I", len(data)) + data + b"\0" * pad


def read_string(body):
    """The Wayland string at the start of `body`."""
    (length,) = struct.unpack("<I", body[:4])
    return body[4:4 + length - 1].decode()


class Connection:
    """A connection to the compositor at `path`, by default the one
    `WAYLAND_DISPLAY` names in `XDG_RUNTIME_DIR`."""

    def __init__(self, path=None):
        if path is None:
            path = os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"])
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(path)
        self.buf = b""
        self.last_id = DISPLAY
        self.registry = None

    def new_id(self):
        """The id for a new object."""
        self.last_id += 1
        return self.last_id

    def send(self, obj, opcode, payload=b"", fds=()):
        """Request `opcode` of `obj`, its arguments packed in `payload`, the
        file descriptors `fds` going with it."""
        message = struct.pack("<II", obj, ((8 + len(payload)) << 16) | opcode) + payload
        if fds:
            socket.send_fds(self.sock, [message], list(fds))
        else:
            self.sock.sendall(message)

    def events(self, deadline=None, stop=None):
        """The events the compositor sends, as (object, opcode, body), until
        `deadline` (a time.monotonic() value) if one is given, or until
        `stop()` says so (asked five times a second) if it's given."""
        while True:
            while len(self.buf) >= 8:
                obj, word = struct.unpack("<II", self.buf[:8])
                size, opcode = word >> 16, word & 0xFFFF
                if size < 8:
                    raise RuntimeError(f"a message of {size} bytes: the compositor broke the protocol")
                if len(self.buf) < size:
                    break
                body, self.buf = self.buf[8:size], self.buf[size:]
                if obj == DISPLAY and opcode == 0:  # error
                    fail(f"protocol error: {body!r}")
                yield obj, opcode, body
            if stop is not None and stop():
                return
            timeout = 0.2 if stop is not None else None
            if deadline is not None:
                left = deadline - time.monotonic()
                if left <= 0:
                    return
                timeout = left if timeout is None else min(timeout, left)
            self.sock.settimeout(timeout)
            try:
                data = self.sock.recv(1 << 16)
            except (socket.timeout, InterruptedError):
                continue
            if not data:
                fail("the compositor closed the connection")
            self.buf += data

    def roundtrip(self, deadline=None, on_event=None):
        """Wait for the compositor to have handled every request sent so far
        (wl_display.sync), giving `on_event` the events that come meanwhile."""
        callback = self.new_id()
        self.send(DISPLAY, 0, struct.pack("<I", callback))  # sync
        for obj, opcode, body in self.events(deadline):
            if obj == callback:
                return
            if on_event is not None:
                on_event(obj, opcode, body)
        fail("the compositor didn't answer in time")

    def globals(self, deadline=None):
        """The compositor's globals: the registry name of each interface's
        first one."""
        self.registry = self.new_id()
        self.send(DISPLAY, 1, struct.pack("<I", self.registry))  # get_registry
        found = {}

        def on_event(obj, opcode, body):
            if obj == self.registry and opcode == 0:  # global
                (name,) = struct.unpack("<I", body[:4])
                found.setdefault(read_string(body[4:]), name)

        self.roundtrip(deadline, on_event)
        return found

    def bind(self, name, interface, version):
        """A new object of the global `name` (from `globals`), which is an
        `interface`, at `version`: its id."""
        new = self.new_id()
        self.send(self.registry, 0, struct.pack("<I", name) + string(interface)
                  + struct.pack("<II", version, new))
        return new

    def bind_globals(self, wanted, deadline=None):
        """The globals `wanted` (interface: version) bound, the first of
        each: their ids by interface. One missing ends the script."""
        found = self.globals(deadline)
        missing = [interface for interface in wanted if interface not in found]
        if missing:
            fail("missing " + ", ".join(missing))
        return {
            interface: self.bind(found[interface], interface, version)
            for interface, version in wanted.items()
        }

    def capture_first_output(self, deadline=None, stop=None):
        """An ext-image-copy-capture session of the first output, the
        pointer painted in, once it has said which buffers it takes (until
        `deadline`, or `stop()`: see `events`): the globals it bound (by
        interface, wl_shm among them), the session, the buffers' (width,
        height) and the shm formats they may have, in its order. The
        session stopped, or no size or format, ends the script."""
        bound = self.bind_globals({
            "wl_shm": 1,
            "wl_output": 1,
            "ext_output_image_capture_source_manager_v1": 1,
            "ext_image_copy_capture_manager_v1": 1,
        }, deadline)
        source, session = self.new_id(), self.new_id()
        self.send(bound["ext_output_image_capture_source_manager_v1"], 0,
                  struct.pack("<II", source, bound["wl_output"]))  # create_source
        paint_cursors = 1
        self.send(bound["ext_image_copy_capture_manager_v1"], 0,
                  struct.pack("<III", session, source, paint_cursors))  # create_session
        size = None
        formats = []
        for obj, opcode, body in self.events(deadline, stop):
            if obj == session and opcode == 0:  # buffer_size
                size = struct.unpack("<II", body[:8])
            elif obj == session and opcode == 1:  # shm_format
                formats.append(struct.unpack("<I", body[:4])[0])
            elif obj == session and opcode == 4:  # done
                break
            elif obj == session and opcode == 5:  # stopped
                fail("the capture session stopped")
        if size is None or not formats:
            fail(f"no buffer constraints (size {size}, formats {formats})")
        return bound, session, size, formats

    def shm_buffers(self, wl_shm, size, shm_format, count, name):
        """`count` wl_buffers of `size` (width, height) at 4 bytes a pixel, in
        one pool of `wl_shm`, and the pool's memory mapped: buffer `i` is
        `size` bytes from `i * width * height * 4`. Some Python builds lack
        os.memfd_create (one on NixOS did): an unlinked file in the runtime
        directory serves as well."""
        width, height = size
        stride = width * 4
        length = stride * height
        if hasattr(os, "memfd_create"):
            fd = os.memfd_create(name)
        else:
            fd, path = tempfile.mkstemp(prefix=name + "-", dir=os.environ.get("XDG_RUNTIME_DIR"))
            os.unlink(path)
        try:
            os.ftruncate(fd, length * count)
            memory = mmap.mmap(fd, length * count)
            pool = self.new_id()
            self.send(wl_shm, 0, struct.pack("<Ii", pool, length * count), fds=[fd])  # create_pool
        finally:
            os.close(fd)
        buffers = []
        for i in range(count):
            buffer = self.new_id()
            self.send(pool, 0, struct.pack("<IiiiiI", buffer, i * length, width, height, stride,
                                           shm_format))  # create_buffer
            buffers.append(buffer)
        return buffers, memory

    def wait_closed(self):
        """Wait for the compositor to close the connection."""
        self.sock.settimeout(None)
        while self.sock.recv(1 << 16):
            pass
