// What the machine is doing, sampled.
//
// Kept apart from the drawing on purpose: `dashboard.ts` renders a `Snapshot`
// and nothing else, so the same frame can be drawn from a canned one. That is
// what makes a program whose whole point is live data checkable at all, and
// `benchmarks/tui/scenes/monitor.ts` is where the canned one is drawn.
import { readFileSync, readdirSync } from "node:fs";
import { cpus, freemem, hostname, loadavg, totalmem, uptime } from "node:os";

export class Proc {
  pid: number;
  name: string;
  /// The command line, which is what tells two `chromium` apart. Empty for a
  /// kernel thread, which has none.
  command: string;
  state: string;
  cpu: number;
  memKb: number;
  threads: number;

  constructor(
    pid: number,
    name: string,
    command: string,
    state: string,
    cpu: number,
    memKb: number,
    threads: number,
  ) {
    this.pid = pid;
    this.name = name;
    this.command = command;
    this.state = state;
    this.cpu = cpu;
    this.memKb = memKb;
    this.threads = threads;
  }
}

export class Snapshot {
  cores: number[];
  cpu: number;
  memUsed: number;
  memTotal: number;
  swapUsed: number;
  swapTotal: number;
  load: number[];
  uptime: number;
  host: string;
  procs: Proc[];
  rxRate: number;
  txRate: number;
  cpuHistory: number[];
  netHistory: number[];
  coreHistory: number[][];

  constructor(
    cores: number[],
    cpu: number,
    memUsed: number,
    memTotal: number,
    swapUsed: number,
    swapTotal: number,
    load: number[],
    up: number,
    host: string,
    procs: Proc[],
    rxRate: number,
    txRate: number,
    cpuHistory: number[],
    netHistory: number[],
    coreHistory: number[][],
  ) {
    this.cores = cores;
    this.cpu = cpu;
    this.memUsed = memUsed;
    this.memTotal = memTotal;
    this.swapUsed = swapUsed;
    this.swapTotal = swapTotal;
    this.load = load;
    this.uptime = up;
    this.host = host;
    this.procs = procs;
    this.rxRate = rxRate;
    this.txRate = txRate;
    this.cpuHistory = cpuHistory;
    this.netHistory = netHistory;
    this.coreHistory = coreHistory;
  }
}

function readOr(path: string, fallback: string): string {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return fallback;
  }
}

/// `/proc/meminfo`, as kilobytes by key. Two passes over the file would be two
/// reads of the same page cache; one map is enough for the four keys wanted.
function meminfo(): Map<string, number> {
  const out = new Map<string, number>();
  const text = readOr("/proc/meminfo", "");
  for (const line of text.split("\n")) {
    const colon = line.indexOf(":");
    if (colon < 0) continue;
    const key = line.slice(0, colon);
    const rest = line.slice(colon + 1).trim();
    const space = rest.indexOf(" ");
    out.set(key, Number(space < 0 ? rest : rest.slice(0, space)));
  }
  return out;
}

/// The bytes in and out across every interface but the loopback, which is the
/// machine talking to itself and is not what a network graph is about.
function netTotals(): number[] {
  let rx = 0;
  let tx = 0;
  const text = readOr("/proc/net/dev", "");
  const lines = text.split("\n");
  for (let i = 2; i < lines.length; i++) {
    const line = lines[i]!;
    const colon = line.indexOf(":");
    if (colon < 0) continue;
    const name = line.slice(0, colon).trim();
    if (name === "lo") continue;
    const fields = line.slice(colon + 1).trim().split(/\s+/);
    if (fields.length < 9) continue;
    rx += Number(fields[0]!);
    tx += Number(fields[8]!);
  }
  return [rx, tx];
}

/// A process, from `/proc/<pid>/stat`.
///
/// The name is in parentheses and may contain spaces and parentheses of its
/// own, which is why the fields are taken from after the **last** `)` rather
/// than by splitting the line: a process called `(a b) c` breaks every reader
/// that does not.
function procStat(pid: number, jiffies: Map<number, number>, elapsed: number, hz: number): Proc | undefined {
  const text = readOr(`/proc/${pid}/stat`, "");
  const close = text.lastIndexOf(")");
  const open = text.indexOf("(");
  if (close < 0 || open < 0 || close < open) return undefined;
  const name = text.slice(open + 1, close);
  const fields = text.slice(close + 2).trim().split(" ");
  if (fields.length < 22) return undefined;
  // `/proc/pid/stat` counts its fields from 1 at `pid`, so field 3 is the
  // first one here: state, and utime and stime are 14 and 15.
  const state = fields[0]!;
  const utime = Number(fields[11]!);
  const stime = Number(fields[12]!);
  const threads = Number(fields[17]!);
  const rss = Number(fields[21]!);
  const total = utime + stime;
  const before = jiffies.get(pid);
  jiffies.set(pid, total);
  // The first sighting has nothing to subtract from, so it is reported at
  // zero rather than at its whole lifetime's average, which is what `top`
  // shows on its first frame and is not what anyone reads it for.
  const cpu = before === undefined || elapsed <= 0
    ? 0
    : ((total - before) / hz / elapsed) * 100;
  // `/proc/<pid>/cmdline` separates its arguments with NULs and a kernel
  // thread has none at all, which is what the empty answer means.
  const raw = readOr(`/proc/${pid}/cmdline`, "");
  const command = raw.split("\u0000").filter((a) => a !== "").join(" ");
  return new Proc(pid, name, command, state, cpu, (rss * 4096) / 1024, threads);
}

/// The sampler, which is what holds the history and the previous readings.
///
/// A `Snapshot` is a frame's worth of answers and holds no state of its own;
/// everything that has to be remembered between frames is here.
export class Sampler {
  #prevCore: number[][];
  #prevNet: number[];
  #prevAt: number;
  #jiffies: Map<number, number>;
  #cpuHistory: number[];
  #netHistory: number[];
  #coreHistory: number[][];
  #hz: number;
  #depth: number;

  constructor(depth: number) {
    this.#prevCore = [];
    this.#prevNet = [0, 0];
    this.#prevAt = 0;
    this.#jiffies = new Map<number, number>();
    this.#cpuHistory = [];
    this.#netHistory = [];
    this.#coreHistory = [];
    // The kernel's tick, which every `/proc` time is counted in. 100 on every
    // Linux this runs on; there is no portable way to ask without `sysconf`.
    this.#hz = 100;
    this.#depth = depth;
  }

  sample(now: number): Snapshot {
    const elapsed = this.#prevAt === 0 ? 0 : (now - this.#prevAt) / 1000;
    this.#prevAt = now;

    // --- the cores, from the cumulative times `os.cpus()` reads
    const info = cpus();
    const busy: number[] = [];
    const current: number[][] = [];
    for (let i = 0; i < info.length; i++) {
      const t = info[i]!.times;
      const total = t.user + t.nice + t.sys + t.idle + t.irq;
      current.push([total, t.idle]);
      const was = this.#prevCore[i];
      if (was === undefined || total <= was[0]!) {
        busy.push(0);
        continue;
      }
      const dTotal = total - was[0]!;
      const dIdle = t.idle - was[1]!;
      busy.push(dTotal <= 0 ? 0 : Math.max(0, Math.min(1, 1 - dIdle / dTotal)));
    }
    this.#prevCore = current;
    let cpu = 0;
    for (const b of busy) cpu += b;
    cpu = busy.length === 0 ? 0 : cpu / busy.length;

    while (this.#coreHistory.length < busy.length) this.#coreHistory.push([]);
    for (let i = 0; i < busy.length; i++) {
      const h = this.#coreHistory[i]!;
      h.push(busy[i]! * 100);
      if (h.length > this.#depth) h.shift();
    }
    this.#cpuHistory.push(cpu * 100);
    if (this.#cpuHistory.length > this.#depth) this.#cpuHistory.shift();

    // --- memory
    const mem = meminfo();
    const memTotal = mem.get("MemTotal") ?? totalmem() / 1024;
    const available = mem.get("MemAvailable") ?? freemem() / 1024;
    const swapTotal = mem.get("SwapTotal") ?? 0;
    const swapFree = mem.get("SwapFree") ?? 0;

    // --- network, as a rate rather than a total
    const net = netTotals();
    let rxRate = 0;
    let txRate = 0;
    if (elapsed > 0 && net[0]! >= this.#prevNet[0]!) {
      rxRate = (net[0]! - this.#prevNet[0]!) / elapsed;
      txRate = (net[1]! - this.#prevNet[1]!) / elapsed;
    }
    this.#prevNet = net;
    this.#netHistory.push(rxRate + txRate);
    if (this.#netHistory.length > this.#depth) this.#netHistory.shift();

    // --- processes
    const procs: Proc[] = [];
    let names: string[] = [];
    try {
      names = readdirSync("/proc");
    } catch {
      names = [];
    }
    for (const entry of names) {
      const pid = Number(entry);
      if (!Number.isInteger(pid) || pid <= 0) continue;
      const p = procStat(pid, this.#jiffies, elapsed, this.#hz);
      if (p !== undefined) procs.push(p);
    }

    const cores = this.#coreHistory.map((h) => h.slice());
    return new Snapshot(
      busy,
      cpu,
      memTotal - available,
      memTotal,
      swapTotal - swapFree,
      swapTotal,
      loadavg(),
      uptime(),
      hostname(),
      procs,
      rxRate,
      txRate,
      this.#cpuHistory.slice(),
      this.#netHistory.slice(),
      cores,
    );
  }
}
