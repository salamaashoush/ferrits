#!/usr/bin/env python3
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
CASES = ("integer_sqrt", "gcd", "vector3", "matrix", "transform_points3")
TARGET_CPU = "x86-64-v2"
WARMUPS = 2


def digest(path):
    with Path(path).open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def sources():
    paths = [HERE / "workload.ts", HERE / "workload.rs", HERE / "package.json", HERE / "run.py"]
    paths += sorted((ROOT / "lib/@ferrits/math").glob("*.ts"))
    paths.append(ROOT / "lib/@ferrits/math/package.json")
    return {str(path.relative_to(ROOT)): digest(path) for path in paths}


def save(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def run(command, out, name):
    command = [str(arg) for arg in command]
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, timeout=600)
    (out / f"{name}.stdout").write_text(result.stdout)
    (out / f"{name}.stderr").write_text(result.stderr)
    save(out / f"{name}.command.json", {"argv": command, "exit_code": result.returncode})
    if result.returncode:
        raise RuntimeError(f"{name} exited {result.returncode}:\n{result.stderr}\n{result.stdout}")
    return result.stdout


def parse(output, case, count, seed, phase):
    fields = output.split()
    if len(fields) != 7 or fields[:4] != ["library", case, str(count), str(seed)] or fields[6] != "ns":
        raise AssertionError(f"invalid workload output: {output!r}")
    checksum, elapsed = int(fields[4]), int(fields[5])
    if not 0 <= checksum <= 0xffffffffffffffff or elapsed < 0:
        raise AssertionError(f"invalid checksum or elapsed time: {output!r}")
    if (phase == "check" and elapsed != 0) or (phase == "time" and elapsed == 0):
        raise AssertionError(f"wrong clock behavior for {phase}: {output!r}")
    return checksum, elapsed


def command(prepared, engine):
    if engine == "node":
        return [prepared["node"], "--conditions=ferrits", HERE / "workload.ts"]
    return [prepared["binaries"][engine]["path"]]


def check(prepared, out):
    checks = []
    for case in CASES:
        for count, seed in [(1, 0), (7, 1), (1025, 2654435769), (2051, 4294967295)]:
            results = {}
            for engine in ("rust", "node", "ferrits"):
                output = run([*command(prepared, engine), case, count, seed, "check"], out,
                             f"{case}-{count}-{seed}-{engine}")
                results[engine], _ = parse(output, case, count, seed, "check")
            checks.append({"case": case, "iterations": count, "seed": seed, "checksums": results})
            save(out / "correctness.json", checks)
            if len(set(results.values())) != 1:
                raise AssertionError(f"{case}, count={count}, seed={seed}: {results}")
        print(f"{case}: Rust, Node and ferrits agree bit-for-bit", flush=True)


def prepare(args):
    if platform.machine() not in ("x86_64", "AMD64"):
        raise RuntimeError("this suite currently requires an x86-64 host for matching x86-64-v2 builds")
    base = ROOT / "target/bench/math"
    base.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="prepared-", dir=base))
    print(f"Artifacts: {out}", flush=True)
    compiler = Path(args.compiler).resolve()
    node, rustc = shutil.which("node"), shutil.which("rustc")
    if not node or not rustc:
        raise RuntimeError("Node and rustc must already be installed")
    initial_sources = sources()
    compiler_digest = digest(compiler)
    run([node, ROOT / "node_modules/typescript/bin/tsc", "--noEmit", "--strict",
         "--noUncheckedIndexedAccess", "--target", "ES2022", "--module", "ESNext",
         "--moduleResolution", "bundler", "--customConditions", "ferrits",
         "--allowImportingTsExtensions", "--types", "node", HERE / "workload.ts"], out, "typecheck")
    run([compiler, "build", "--release", "--lto", "fat", "--target-cpu", TARGET_CPU,
         HERE / "workload.ts", "-o", out / "ferrits"], out, "build-ferrits")
    run([rustc, "--edition=2024", "-Copt-level=3", "-Clto=fat", "-Ccodegen-units=1",
         f"-Ctarget-cpu={TARGET_CPU}", "-Cllvm-args=-fp-contract=off",
         HERE / "workload.rs", "-o", out / "rust"], out, "build-rust")
    prepared = {
        "schema": 1,
        "target_cpu": TARGET_CPU,
        "lto": "fat",
        "sources": initial_sources,
        "node": node,
        "compiler": {"path": str(compiler), "sha256": compiler_digest},
        "clang_override": os.environ.get("FERRITS_CLANG"),
        "versions": {
            "node": run([node, "--version"], out, "node-version").strip(),
            "rustc": run([rustc, "--version", "--verbose"], out, "rustc-version").strip(),
        },
        "binaries": {engine: {"path": str(out / engine), "sha256": digest(out / engine)}
                     for engine in ("rust", "ferrits")},
    }
    check(prepared, out)
    if sources() != initial_sources:
        raise RuntimeError("sources changed during preparation; discard these results and prepare again")
    if digest(compiler) != compiler_digest:
        raise RuntimeError("compiler changed during preparation; prepare again before measuring")
    prepared["correctness_passed"] = True
    save(out / "prepared.json", prepared)
    print(f"Prepared and checked. Timing is a separate command:\n"
          f"python3 benchmarks/math/run.py time --artifacts {out} --cpu 0", flush=True)


def load_prepared(path):
    path = path.resolve()
    prepared = json.loads((path / "prepared.json").read_text())
    if prepared.get("schema") != 1 or not prepared.get("correctness_passed"):
        raise RuntimeError("preparation did not finish correctness verification")
    if prepared["sources"] != sources():
        raise RuntimeError("suite or library sources changed; prepare again before measuring")
    for engine, binary in prepared["binaries"].items():
        if digest(binary["path"]) != binary["sha256"]:
            raise RuntimeError(f"{engine} binary changed after preparation")
    return prepared


def measure(args, prepared):
    if args.cpu is not None:
        os.sched_setaffinity(0, {args.cpu})
    out = Path(tempfile.mkdtemp(prefix="timing-", dir=args.artifacts))
    print(f"Raw samples: {out}", flush=True)
    report = {"target_cpu": TARGET_CPU, "lto": "fat", "iterations": args.iterations,
              "seed": args.seed, "warmup_pairs": WARMUPS, "sample_pairs": args.samples,
              "cpu_affinity": sorted(os.sched_getaffinity(0)),
              "prepared": str(args.artifacts.resolve() / "prepared.json"), "cases": {}}
    for case in args.cases:
        times = {"rust": [], "ferrits": []}
        expected = None
        samples = []
        for pair in range(WARMUPS + args.samples):
            order = ("rust", "ferrits") if pair % 2 == 0 else ("ferrits", "rust")
            for engine in order:
                output = run([*command(prepared, engine), case, args.iterations, args.seed, "time"], out,
                             f"{case}-{pair}-{engine}")
                checksum, elapsed = parse(output, case, args.iterations, args.seed, "time")
                samples.append({"pair": pair, "engine": engine, "warmup": pair < WARMUPS,
                                "elapsed_ns": elapsed, "checksum": checksum})
                save(out / f"{case}-raw.json", samples)
                if expected is None:
                    expected = checksum
                if checksum != expected:
                    raise AssertionError(f"{case}: {engine} checksum {checksum}, expected {expected}")
                if pair >= WARMUPS:
                    times[engine].append(elapsed)
        medians = {engine: statistics.median(values) for engine, values in times.items()}
        accepted = medians["ferrits"] <= medians["rust"]
        report["cases"][case] = {"samples_ns": times, "median_ns": medians, "checksum": expected,
                                 "ferrits_over_rust": medians["ferrits"] / medians["rust"],
                                 "accepted": accepted}
        save(out / "performance.json", report)
        print(f"{case}: Rust {medians['rust']} ns, ferrits {medians['ferrits']} ns, "
              f"{'PASS' if accepted else 'FAIL'}", flush=True)
    if not all(case["accepted"] for case in report["cases"].values()):
        raise RuntimeError("strict performance acceptance failed: ferrits median exceeds Rust")


def main():
    parser = argparse.ArgumentParser(description="Prepare/check separately from paired, strict math-library timing")
    parser.add_argument("mode", choices=("prepare", "check", "time"))
    parser.add_argument("--artifacts", type=Path)
    parser.add_argument("--compiler", default=os.environ.get("FERRITS", str(ROOT / "target/release/ferrits")))
    parser.add_argument("--iterations", type=int, default=100000)
    parser.add_argument("--samples", type=int, default=9)
    parser.add_argument("--seed", type=int, default=2654435769)
    parser.add_argument("--cpu", type=int)
    parser.add_argument("--cases", nargs="+", choices=CASES, default=list(CASES))
    args = parser.parse_args()
    if not 1 <= args.iterations <= 9007199254740991 or args.samples < 3 or args.samples % 2 == 0:
        parser.error("iterations must be positive and safe; samples must be odd and at least three")
    if not 0 <= args.seed <= 4294967295:
        parser.error("seed must be an unsigned 32-bit integer")
    if len(set(args.cases)) != len(args.cases):
        parser.error("cases must not contain duplicates")
    if args.mode == "prepare":
        if args.artifacts:
            parser.error("prepare always creates a fresh artifact directory")
        prepare(args)
        return
    if not args.artifacts:
        parser.error("check and time require --artifacts from a completed prepare")
    prepared = load_prepared(args.artifacts)
    if args.mode == "check":
        out = Path(tempfile.mkdtemp(prefix="check-", dir=args.artifacts))
        check(prepared, out)
    else:
        measure(args, prepared)


if __name__ == "__main__":
    main()
