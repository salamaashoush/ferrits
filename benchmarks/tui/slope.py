#!/usr/bin/env python3
"""What one frame costs, by the difference between two runs.

A per-frame number from a single run is dominated by what happens once: the
terminal setup, the teardown, and the first flush, which is always a full
repaint because there is nothing on the screen to diff against. Running at two
frame counts and dividing the difference removes all three, whatever they cost.

Median of three, because a machine that is not quiet moves the mean and not the
middle.
"""
import os, statistics, subprocess, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from onpty import run

LOW = int(os.environ.get("LOW", "200"))
HIGH = int(os.environ.get("HIGH", "2200"))
REPEATS = int(os.environ.get("REPEATS", "3"))
COLS = int(os.environ.get("COLS", "120"))
ROWS = int(os.environ.get("ROWS", "40"))
TERM = os.environ.get("TERM_NAME", "xterm-ferrits-golden")


def once(binary, frames, full, wide):
    out, err, code = run(
        [binary, str(frames), full, wide], COLS, ROWS,
        env={"TERM": TERM, "COLORTERM": "truecolor"},
    )
    if code != 0:
        raise SystemExit(f"{binary} exited {code}: {err.decode(errors='replace')[:200]}")
    ns = 0
    for tok in err.split():
        if tok.startswith(b"ns="):
            ns = int(tok[3:])
    return ns, len(out)


def slope(binary, full, wide):
    us, byt = [], []
    for _ in range(REPEATS):
        lo_ns, lo_b = once(binary, LOW, full, wide)
        hi_ns, hi_b = once(binary, HIGH, full, wide)
        n = HIGH - LOW
        us.append((hi_ns - lo_ns) / n / 1000)
        byt.append((hi_b - lo_b) / n)
    return statistics.median(us), statistics.median(byt)


if __name__ == "__main__":
    binary = sys.argv[1]
    print(f"{COLS}x{ROWS}, marginal cost of one frame ({LOW} against {HIGH} frames, "
          f"median of {REPEATS})")
    print(f"{'scene':22s} {'us/frame':>10s} {'bytes/frame':>12s}")
    for full, wide, name in [
        ("0", "0", "partial, ascii"),
        ("1", "0", "full, ascii"),
        ("0", "1", "partial, wide+emoji"),
        ("1", "1", "full, wide+emoji"),
    ]:
        t, b = slope(binary, full, wide)
        print(f"{name:22s} {t:10.1f} {b:12.1f}")
