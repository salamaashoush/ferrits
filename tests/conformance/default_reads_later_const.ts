const base = 3;
const limits = { depth: { max: base, min: 1 }, name: "limits" } as {
  depth: { max: number; min: number };
  name: string;
};

function clamp(n: number, max = limits.depth.max, label = limits.name.toUpperCase()): string {
  return `${label}:${Math.min(n, max)}`;
}

class Meter {
  read(n: number, min = limits.depth.min): number {
    return Math.max(n, min);
  }
  static scale(n: number, by = limits.depth.max): number {
    return n * by;
  }
}

type JoinArgs = Parameters<typeof import("node:path").join>;
const parts: JoinArgs = ["a", "b"];

console.log(clamp(9), clamp(9, 5, "x"));
console.log(new Meter().read(0), Meter.scale(2));
console.log(parts.join("/"));
