// `path.matchesGlob`, against the matcher `fs.globSync` walks with.

import { matchesGlob } from "node:path";
const cases: [string, string][] = [
  ["packages/a", "packages/*"], ["packages/a/b", "packages/*"], ["packages/a/b", "packages/**"],
  ["src/x.ts", "src/*.{ts,js}"], ["src/.hidden.ts", "src/*.ts"], ["a/b/c.txt", "**/*.txt"],
  ["apps/web", "apps/[a-w]*"], ["apps/zed", "apps/[a-w]*"], ["x", "x"], ["x/", "x"], ["docs", "!docs"],
];
for (const [p, g] of cases) console.log(p, g, matchesGlob(p, g));
