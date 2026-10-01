interface Failure {
  status?: number;
  message: string;
}

function describe(failure: Failure | null): string {
  if (failure?.status !== undefined && failure.status > 399) {
    return `${failure.message} (${failure.status})`;
  }
  return failure === null ? "none" : failure.message;
}

console.log(describe(null));
console.log(describe({ message: "gone", status: 410 }));
console.log(describe({ message: "fine" }));

interface Parsed {
  algorithm: string;
  digest: string;
}

function parse(text: string): Parsed | undefined {
  const at = text.indexOf("-");
  return at < 0 ? undefined : { algorithm: text.slice(0, at), digest: text.slice(at + 1) };
}

function same(a: string, b: string): boolean {
  const [x, y] = [parse(a), parse(b)];
  if (!x || !y) return false;
  return x.algorithm === y.algorithm && x.digest === y.digest;
}

console.log(same("sha512-abc", "sha512-abc"), same("sha512-abc", "sha1-abc"), same("bad", "sha1-x"));

interface Workspace {
  path: string;
  name: string;
}

function lookup(all: Workspace[], wanted: string | undefined): string {
  let found: Workspace | undefined;
  if (wanted !== undefined) {
    found = all.find((w) => w.name === wanted);
  }
  if (found) {
    const match = all.filter((w) => w.path === found.path);
    return `${found.name}:${match.length}`;
  }
  return "missing";
}

const all = [
  { path: "/a", name: "a" },
  { path: "/b", name: "b" },
];
console.log(lookup(all, "b"), lookup(all, "c"), lookup(all, undefined));

function counter(limit: number): number[] {
  let n: number | null = null;
  const out: number[] = [];
  for (let i = 0; i < limit; i++) {
    n = i;
  }
  if (n !== null) {
    out.push(...[1, 2].map((k) => k * n));
  }
  return out;
}

console.log(counter(3), counter(0));

let low = 0;
let high = 0;
[low, high = 9] = [1, undefined];
const [left, right = "default"] = ["given", undefined];
console.log(low, high, left, right);

function firstLength(o: { list?: string[] } | undefined): number {
  if (o?.list?.[0]) return o.list[0].length;
  return -1;
}

console.log(firstLength({ list: ["four"] }), firstLength({ list: [""] }), firstLength(undefined));
