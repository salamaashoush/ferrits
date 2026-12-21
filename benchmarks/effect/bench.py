#!/usr/bin/env python3
"""Benchmark Effect 4.2.1 workloads across ferrits, Bun AOT, Bun, Node, and C."""
import json
import os
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent
REPO = ROOT.parent.parent
FERRITS = Path(os.environ.get("FERRITS_BIN", str(REPO / "target" / "release" / "ferrits")))
OUT = Path("/tmp/effect_bench_bins")
OUT.mkdir(parents=True, exist_ok=True)


def resolve_tool(name: str) -> str:
    env_key = name.upper()
    if os.environ.get(env_key):
        return os.environ[env_key]
    if shutil.which("mise"):
        r = subprocess.run(
            ["mise", "which", name],
            cwd=str(REPO),
            capture_output=True,
            text=True,
        )
        if r.returncode == 0 and r.stdout.strip() and Path(r.stdout.strip()).is_file():
            return r.stdout.strip()
    return shutil.which(name) or name


NODE = resolve_tool("node")
BUN = resolve_tool("bun")

BENCHES = sys.argv[1:] if len(sys.argv) > 1 else [
    "flatmap", "gen_loop", "fibers", "stream", "schema", "services"
]

MEASURE_C = r"""
#define _GNU_SOURCE
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
extern char **environ;
int main(int argc, char **argv) {
    if (argc < 2) return 2;
    struct timespec t0, t1;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    pid_t pid;
    if (posix_spawnp(&pid, argv[1], NULL, NULL, argv + 1, environ) != 0) {
        perror("posix_spawnp");
        return 127;
    }
    int status = 0;
    struct rusage ru;
    if (wait4(pid, &status, 0, &ru) < 0) {
        perror("wait4");
        return 127;
    }
    clock_gettime(CLOCK_MONOTONIC, &t1);
    double wall_ms = (t1.tv_sec - t0.tv_sec) * 1000.0 + (t1.tv_nsec - t0.tv_nsec) / 1e6;
    fprintf(stderr, "MEASURE_META %.3f %ld\n", wall_ms, ru.ru_maxrss);
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128;
}
"""

def ensure_measurer():
    helper = OUT / "measure_rss"
    if not helper.exists():
        src = OUT / "measure_rss.c"
        src.write_text(MEASURE_C)
        r = subprocess.run(["clang", "-O2", str(src), "-o", str(helper)], capture_output=True, text=True)
        if r.returncode != 0:
            raise RuntimeError(f"clang measure_rss failed:\n{r.stderr}")
    return str(helper)

MEASURER = ensure_measurer()

def run_measured(cmd, runs=5):
    walls = []
    interns = []
    rss_kb = []
    result = None
    for _ in range(runs):
        r = subprocess.run([MEASURER, *cmd], capture_output=True, text=True, timeout=120)
        if r.returncode != 0:
            raise RuntimeError(f"cmd {cmd} failed (rc={r.returncode}): {r.stderr}")
        out = r.stdout.strip()
        err_lines = r.stderr.strip().splitlines()
        meta_line = [ln for ln in err_lines if ln.startswith("MEASURE_META ")]
        if not meta_line:
            raise RuntimeError(f"missing MEASURE_META for {cmd}: {r.stderr}")
        _, w_s, rss_s = meta_line[-1].split()
        data = json.loads(out.splitlines()[-1])
        result = data["result"]
        walls.append(float(w_s))
        interns.append(float(data["ms"]))
        rss_kb.append(int(rss_s))
    return {
        "result": result,
        "wall_ms": round(statistics.median(walls), 2),
        "compute_ms": round(statistics.median(interns), 2),
        "rss_mb": round(statistics.median(rss_kb) / 1024.0, 2),
    }

def build_ferrits(name):
    src = ROOT / f"{name}.ts"
    dst = OUT / f"ferrits_{name}"
    cmd = [
        "systemd-run", "--user", "--scope", "-q",
        "-p", "MemoryMax=4G", "-p", "MemorySwapMax=0",
        str(FERRITS), "build", "--release", "--lto=thin", "--target-cpu=native",
        "--unchecked-index", str(src), "-o", str(dst)
    ]
    t0 = time.perf_counter()
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=600)
    bt = time.perf_counter() - t0
    if r.returncode != 0:
        raise RuntimeError(f"ferrits build {name} failed ({bt:.1f}s):\n{r.stderr}")
    return dst, round(bt, 1), round(dst.stat().st_size / 1024.0, 1)

def build_bun_compile(name):
    src = ROOT / f"{name}.ts"
    dst = OUT / f"buncmp_{name}"
    r = subprocess.run(
        [BUN, "build", "--compile", "--minify", str(src), "--outfile", str(dst)],
        capture_output=True, text=True, timeout=120
    )
    if r.returncode != 0:
        raise RuntimeError(f"bun build --compile {name} failed:\n{r.stderr}")
    return dst, round(dst.stat().st_size / 1024.0, 1)


def build_bun_aot_trim(name):
    src = ROOT / f"{name}.ts"
    dst = OUT / f"bunaot_{name}"
    r = subprocess.run(
        [BUN, "build", "--compile", "--aot", "--trim", str(src), "--outfile", str(dst)],
        capture_output=True, text=True, timeout=120
    )
    if r.returncode != 0:
        return None, 0.0
    return dst, round(dst.stat().st_size / 1024.0, 1)

def build_c(name):
    src = ROOT / "c" / f"{name}.c"
    if not src.exists():
        return None, 0.0
    dst = OUT / f"c_{name}"
    r = subprocess.run(
        ["clang", "-O3", "-march=native", str(src), "-o", str(dst)],
        capture_output=True, text=True, timeout=30
    )
    if r.returncode != 0:
        raise RuntimeError(f"clang {name} failed:\n{r.stderr}")
    return dst, round(dst.stat().st_size / 1024.0, 1)

rows = []
for name in BENCHES:
    print(f"=== Benchmarking {name} ===", flush=True)
    src = str(ROOT / f"{name}.ts")
    node_m = run_measured([NODE, "--no-warnings", src])
    bun_m = run_measured([BUN, "run", src])
    buncmp_bin, buncmp_kb = build_bun_compile(name)
    buncmp_m = run_measured([str(buncmp_bin)])
    bunaot_bin, bunaot_kb = build_bun_aot_trim(name)
    bunaot_m = run_measured([str(bunaot_bin)]) if bunaot_bin else None
    ts_bin, ts_bt, ts_kb = build_ferrits(name)
    ts_m = run_measured([str(ts_bin)])
    assert ts_m["result"] == node_m["result"], f"{name} mismatch: ferrits={ts_m['result']} vs node={node_m['result']}"
    c_bin, c_kb = build_c(name)
    c_m = run_measured([str(c_bin)]) if c_bin else None
    row = {
        "name": name,
        "ferrits": {**ts_m, "build_s": ts_bt, "bin_kb": ts_kb},
        "bun_aot_trim": ({**bunaot_m, "bin_kb": bunaot_kb} if bunaot_m else None),
        "bun_compile": {**buncmp_m, "bin_kb": buncmp_kb},
        "bun": bun_m,
        "node": node_m,
        "c": ({**c_m, "bin_kb": c_kb} if c_m else None),
    }
    rows.append(row)
    print(
        f"  ferrits    : compute={ts_m['compute_ms']:7.2f}ms  wall={ts_m['wall_ms']:7.2f}ms  RSS={ts_m['rss_mb']:6.2f}MB  bin={ts_kb:7.1f}KB  (build={ts_bt}s)\n"
        + (f"  bunAOT+trim: compute={bunaot_m['compute_ms']:7.2f}ms  wall={bunaot_m['wall_ms']:7.2f}ms  RSS={bunaot_m['rss_mb']:6.2f}MB  bin={bunaot_kb:7.1f}KB\n" if bunaot_m else "")
        + f"  bunCompile : compute={buncmp_m['compute_ms']:7.2f}ms  wall={buncmp_m['wall_ms']:7.2f}ms  RSS={buncmp_m['rss_mb']:6.2f}MB  bin={buncmp_kb:7.1f}KB\n"
        f"  bun        : compute={bun_m['compute_ms']:7.2f}ms  wall={bun_m['wall_ms']:7.2f}ms  RSS={bun_m['rss_mb']:6.2f}MB\n"
        f"  node       : compute={node_m['compute_ms']:7.2f}ms  wall={node_m['wall_ms']:7.2f}ms  RSS={node_m['rss_mb']:6.2f}MB",
        flush=True
    )
    if c_m:
        print(f"  C -O3      : compute={c_m['compute_ms']:7.2f}ms  wall={c_m['wall_ms']:7.2f}ms  RSS={c_m['rss_mb']:6.2f}MB  bin={c_kb:7.1f}KB", flush=True)

print("\nJSON_RESULTS=" + json.dumps(rows))
