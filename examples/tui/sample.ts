// A machine that is not this one, so that a program whose whole point is live
// data has a frame that can be recorded.
//
// `benchmarks/tui/scenes/monitor.ts` draws this through the same
// `dashboard.ts` the live program does, which is what keeps the golden file a
// check on the drawing rather than on the weather.
import { Proc, Snapshot } from "./sysinfo.ts";

function wave(n: number, phase: number, scale: number): number[] {
  const out: number[] = [];
  for (let i = 0; i < n; i++) {
    out.push(Math.round((Math.sin(i / 9 + phase) * 0.5 + 0.5) * scale * 100) / 100);
  }
  return out;
}

export function sample(): Snapshot {
  const cores = [0.07, 0.94, 0.31, 0.62, 0.12, 0.48, 0.88, 0.05];
  const coreHistory: number[][] = [];
  for (let i = 0; i < cores.length; i++) coreHistory.push(wave(60, i * 0.7, 100));

  const procs: Proc[] = [
    new Proc(1, "systemd", "/sbin/init splash", "S", 0.2, 12480, 1),
    new Proc(412, "sshd", "sshd: /usr/bin/sshd -D", "S", 0.0, 8704, 1),
    new Proc(1180, "cargo", "cargo build --release", "R", 96.4, 1048576, 12),
    new Proc(1181, "rustc", "rustc --crate-name ferrits --edition 2024 src/main.rs", "R", 88.1, 2097152, 8),
    new Proc(1209, "clang", "clang -O2 -flto -c runtime/tui.c", "R", 41.7, 524288, 4),
    new Proc(2044, "foot", "foot --title=terminal", "S", 2.3, 65536, 6),
    new Proc(2051, "ferrits", "ferrits run examples/tui/monitor.ts", "R", 17.9, 32768, 2),
    new Proc(3300, "postgres", "postgres -D /var/lib/postgres/data", "S", 1.1, 262144, 9),
    new Proc(3301, "redis-server", "redis-server 127.0.0.1:6379", "S", 0.4, 45056, 4),
    new Proc(4102, "chromium", "/usr/lib/chromium/chromium", "S", 6.8, 786432, 31),
    new Proc(4110, "chromium (gpu)", "/usr/lib/chromium/chromium --type=gpu-process", "S", 3.2, 393216, 14),
    new Proc(5001, "node", "node server.js", "S", 0.9, 98304, 11),
    new Proc(5100, "docker", "dockerd -H fd://", "S", 0.0, 73728, 18),
    new Proc(6001, "kworker/3:1", "", "I", 0.0, 0, 1),
    new Proc(6002, "kworker/5:2", "", "I", 0.0, 0, 1),
    new Proc(7000, "pipewire", "/usr/bin/pipewire", "S", 0.6, 24576, 3),
    new Proc(7001, "wireplumber", "/usr/bin/wireplumber", "S", 0.3, 20480, 5),
    new Proc(8080, "git", "git rev-parse HEAD", "S", 0.0, 16384, 1),
  ];

  return new Snapshot(
    cores,
    0.43,
    11_534_336,
    16_777_216,
    262_144,
    4_194_304,
    [2.41, 1.87, 1.32],
    93_784,
    "workshop",
    procs,
    1_482_112,
    284_672,
    wave(60, 0.4, 100),
    wave(60, 1.1, 2_000_000),
    coreHistory,
  );
}
