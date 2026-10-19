#!/usr/bin/env python3
"""Run a program on a pty of a fixed size and keep every byte it wrote.

A pty and not a pipe, because a TUI that cannot see a terminal does not draw,
and a *controlling* terminal because `tb_init` opens `/dev/tty` first: without
`setsid` plus `TIOCSCTTY` the child has none and the fallback path is what gets
exercised instead of the one every real program takes.
"""
import fcntl, os, pty, select, struct, subprocess, sys, termios, time


def run(argv, cols, rows, env=None, feed=b"", settle=0.10):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def child():
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

    e = dict(os.environ)
    e.update(env or {})
    err_r, err_w = os.pipe()
    p = subprocess.Popen(
        argv, stdin=slave, stdout=slave, stderr=err_w,
        preexec_fn=child, close_fds=True, env=e,
    )
    os.close(err_w)

    out = bytearray()
    err = bytearray()
    live = {master, err_r}

    def drain(timeout):
        ready, _, _ = select.select(list(live), [], [], timeout)
        for fd in ready:
            try:
                d = os.read(fd, 1 << 20)
            except OSError:
                d = b""
            if not d:
                live.discard(fd)
                continue
            (out if fd == master else err).extend(d)

    if feed:
        # After the program has put the terminal in raw mode. Written before
        # that, the bytes are still delivered -- the tty buffers them -- but
        # they arrive through the line discipline the program is about to
        # replace: echoed back, and `\r` made `\n` on the way. A fixed pause
        # was a guess that a sanitised build under the gate's load outlasted,
        # so this waits for the terminal itself to say canonical mode is off.
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline and p.poll() is None:
            if not termios.tcgetattr(slave)[3] & termios.ICANON:
                break
            drain(0.005)
        os.write(master, feed)
    os.close(slave)

    deadline = time.monotonic() + 30
    while live and time.monotonic() < deadline:
        ready, _, _ = select.select(list(live), [], [], 0.25)
        for fd in ready:
            try:
                d = os.read(fd, 1 << 20)
            except OSError:
                live.discard(fd)
                continue
            if not d:
                live.discard(fd)
                continue
            (out if fd == master else err).extend(d)
        if p.poll() is not None and not ready:
            # The program has gone; one more pass for what is still buffered.
            time.sleep(settle)
            for fd in list(live):
                try:
                    d = os.read(fd, 1 << 20)
                except OSError:
                    d = b""
                if d:
                    (out if fd == master else err).extend(d)
            break
    p.wait()
    os.close(master)
    os.close(err_r)
    return bytes(out), bytes(err), p.returncode


if __name__ == "__main__":
    cols, rows = int(sys.argv[1]), int(sys.argv[2])
    term = sys.argv[3]
    # A file of keystrokes to send once the program is up, for a scene about
    # input rather than about drawing. Python's own escapes, so a test can
    # write `\x1b[<0;5;5M` and mean the six bytes of a mouse report.
    feed = b""
    path = os.environ.get("TUI_FEED", "")
    if path:
        feed = open(path, "rb").read().decode("unicode_escape").encode("latin-1")
    out, err, code = run(sys.argv[4:], cols, rows,
                         env={"TERM": term, "COLORTERM": "truecolor"}, feed=feed)
    sys.stdout.buffer.write(out)
    sys.stderr.buffer.write(err)
    sys.exit(code)
