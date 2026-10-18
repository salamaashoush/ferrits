// Shapes tsc-ts's own source is written in, each one a rule this compiler
// held differently from tsc.
import { closeSync, openSync, readSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// A function answering nothing where the callback may answer `void`.
function forEachAncestor(dir: string, cb: (d: string) => boolean | void): void {
  for (const d of [dir, "/"]) if (cb(d) === true) return;
}
const seen: string[] = [];
const lookup = (d: string): void => { seen.push(d); };
forEachAncestor("/tmp", lookup);
forEachAncestor("/b", (d) => d === "/");
console.log(seen.join());

// `concat` with more than one array, and with none.
const a = [1, 2];
const none = a.concat();
none.push(9);
console.log(a.concat([3], [], [4, 5]).join(), none.join(), a.join());

// A collection built from either of two sources.
function rebuild(members: Map<string, number> | undefined): Map<string, number> {
  return new Map(members ?? []);
}
const copy = rebuild(new Map([["Salama", 1]]));
copy.set("b", 2);
console.log(rebuild(undefined).size, copy.size);

// `instanceof` over a value an earlier test narrowed to nothing.
class Node { k = 0 }
class Identifier extends Node { text = "id" }
class PrivateIdentifier extends Node { text = "#p" }
class Factory {
  textOf<T extends Node>(node: T): string {
    if (node instanceof Identifier || node instanceof PrivateIdentifier) return node.text;
    return "other";
  }
}
const f = new Factory();
console.log(f.textOf(new Identifier()), f.textOf(new PrivateIdentifier()), f.textOf(new Node()));

// A method whose return type is read off a body that calls the method itself.
class Pattern { elements: (Pattern | string)[] = [] }
class Exporter {
  done: string[] = [];
  private exportsOf(statements: string[], declaration: Pattern | string) {
    if (statements.length > 5) return false;
    if (declaration instanceof Pattern) {
      for (const e of declaration.elements) this.exportsOf(statements, e);
      return true;
    }
    statements.push(declaration);
    return true;
  }
  run(p: Pattern): boolean {
    const out: string[] = [];
    const r = this.exportsOf(out, p);
    this.done = out;
    return r;
  }
}
const p = new Pattern();
p.elements.push("a", "b");
const x = new Exporter();
console.log(x.run(p), x.done.join());

// `Buffer.write`'s three spellings, and `readSync` from wherever the
// descriptor is.
const chars = new Uint16Array(4);
console.log(Buffer.from(chars.buffer).write("hé", "utf16le"), Array.from(chars).join());
const b = Buffer.alloc(8);
console.log(b.write("abc"), b.write("xy", 4), b.write("zz", 1, 1), b.write("q", 6, "latin1"));
const path = join(tmpdir(), `tsc-ts-shapes-${process.pid}.txt`);
writeFileSync(path, "Salama!");
const fd = openSync(path, "r");
const into = new Uint8Array(4);
console.log(readSync(fd, into, 0, 4, null), Buffer.from(into).toString(), readSync(fd, into, 0, 3, null));
closeSync(fd);

// The calling thread's processor time.
const before = process.threadCpuUsage();
let spin = 0;
for (let i = 0; i < 1e6; i++) spin = (spin + i) % 1000003;
const spent = process.threadCpuUsage(before);
console.log(typeof spent.user, spent.user >= 0, spent.system >= 0, Object.keys(spent).join(), spin > -1);
