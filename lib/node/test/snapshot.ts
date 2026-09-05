// `t.assert.snapshot` and `t.assert.fileSnapshot`, in node's own file format.
//
// A snapshot file is a run of `exports[`<name> <n>`] = `<value>`;` entries
// separated by a blank line and sorted by key, and a value is
// `JSON.stringify(v, null, 2)` between newlines. Both were read off a file node
// wrote rather than out of its documentation, and `just testrunner` compares one
// this writes against one node wrote for the same values.
//
// The serialiser is `JSON.stringify` here as it is there, which means a value
// JSON cannot carry is refused at the call by the same rule that refuses it to
// `JSON.stringify`. Node serialises those through `util.inspect` instead and
// the two would then disagree about the file, so refusing is the honest half.

import fs from "node:fs";

/// One file's entries, read once and written back once.
class Store {
  path: string;
  keys: string[];
  values: string[];
  loaded: boolean;
  dirty: boolean;

  constructor(path: string) {
    this.path = path;
    this.keys = [];
    this.values = [];
    this.loaded = false;
    this.dirty = false;
  }

  load(): void {
    if (this.loaded) { return; }
    this.loaded = true;
    if (!fs.existsSync(this.path)) { return; }
    const text = fs.readFileSync(this.path, "utf8");
    // `exports[` opens an entry, `` `] = ` `` separates the key from the value
    // and ``\n`;`` closes it. Written out rather than matched with a pattern,
    // because a value may contain any of those pieces and a pattern would
    // stop at the first one inside a string.
    let at = 0;
    for (;;) {
      const open = text.indexOf("exports[`", at);
      if (open < 0) { return; }
      const keyEnd = text.indexOf("`] = `\n", open);
      if (keyEnd < 0) { return; }
      const key = text.slice(open + 9, keyEnd);
      const valueStart = keyEnd + 7;
      const close = text.indexOf("\n`;\n", valueStart);
      if (close < 0) { return; }
      this.keys.push(key);
      this.values.push(text.slice(valueStart, close));
      at = close + 4;
    }
  }

  get(key: string): string | null {
    this.load();
    const i = this.keys.indexOf(key);
    return i < 0 ? null : this.values[i]!;
  }

  set(key: string, value: string): void {
    this.load();
    const i = this.keys.indexOf(key);
    if (i < 0) {
      this.keys.push(key);
      this.values.push(value);
    } else if (this.values[i] !== value) {
      this.values[i] = value;
    } else {
      return;
    }
    this.dirty = true;
  }

  /// Sorted by key and separated by a blank line, which is the order node
  /// writes and therefore the order a file it wrote comes back in.
  flush(): void {
    if (!this.dirty) { return; }
    const order: number[] = [];
    for (let i = 0; i < this.keys.length; i++) { order.push(i); }
    for (let i = 1; i < order.length; i++) {
      const v = order[i]!;
      let j = i - 1;
      while (j >= 0 && this.keys[order[j]!]! > this.keys[v]!) {
        order[j + 1] = order[j]!;
        j--;
      }
      order[j + 1] = v;
    }
    const parts: string[] = [];
    for (const i of order) {
      parts.push("exports[`" + this.keys[i]! + "`] = `\n" + this.values[i]! + "\n`;\n");
    }
    fs.writeFileSync(this.path, parts.join("\n"));
    this.dirty = false;
  }
}

const stores: string[] = [];
const opened: Store[] = [];

function store(path: string): Store {
  const i = stores.indexOf(path);
  if (i >= 0) { return opened[i]!; }
  const s = new Store(path);
  stores.push(path);
  opened.push(s);
  return s;
}

/// Written back at the end of the run rather than per assertion, so a suite
/// that snapshots a hundred values reads and writes one file once.
export function flushAll(): void {
  for (const s of opened) { s.flush(); }
}

/// Whether `--test-update-snapshots` was written, which is what turns a
/// missing or differing snapshot from a failure into a write.
export function updating(): boolean {
  for (const a of process.argv) {
    if (a === "--test-update-snapshots" || a === "--update-snapshots") { return true; }
  }
  return false;
}

/// Where a file's snapshots live: node puts them beside the test file with
/// `.snapshot` appended, and `setResolveSnapshotPath` replaces that rule.
let resolvePath: (file: string) => string = (file: string): string => file + ".snapshot";

export function setResolve(fn: (file: string) => string): void {
  resolvePath = fn;
}

export function pathFor(file: string): string {
  return resolvePath(file);
}

/// What a snapshot lookup found.
///
/// `had` is what to compare the value against, and the caller does the
/// comparing: node's message for a mismatch is `strictEqual`'s over the two
/// texts, which the compiler emits at the call and which no string built here
/// could match. `missing` is the one failure this decides on its own, there
/// being nothing to compare against and no instruction to write one.
export type Found = { had: string; missing: string };

/// The comparison's other side, or the write.
///
/// A write answers the value itself, so the comparison that follows passes:
/// under `--test-update-snapshots` there is nothing left to disagree with.
export function compare(file: string, key: string, serialised: string): Found {
  const s = store(pathFor(file));
  const had = s.get(key);
  if (updating() || had === null) {
    if (had === null && !updating()) {
      return {
        had: serialised,
        missing: `Snapshot "${key}" does not exist. Run with --test-update-snapshots to create it`,
      };
    }
    s.set(key, serialised);
    return { had: serialised, missing: "" };
  }
  return { had, missing: "" };
}

/// `fileSnapshot`, which node keeps in a file the call names rather than in
/// the one beside the test.
export function compareFile(path: string, serialised: string): Found {
  if (updating() || !fs.existsSync(path)) {
    if (!fs.existsSync(path) && !updating()) {
      return {
        had: serialised,
        missing: `Snapshot file "${path}" does not exist. Run with --test-update-snapshots to create it`,
      };
    }
    fs.writeFileSync(path, serialised);
    return { had: serialised, missing: "" };
  }
  return { had: fs.readFileSync(path, "utf8"), missing: "" };
}
