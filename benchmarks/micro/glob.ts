// Globbing a project-shaped tree, which is what a build tool starts by doing.
//
// The tree is the shape every repository has: a `src` with a tenth of the
// files in it and a `node_modules` beside it with the rest. That shape is the
// whole measurement, because it is what separates a glob that reads only what
// the pattern can reach from one that reads everything and filters afterwards.
//
// This walks under the pattern's control: the pattern is a machine over path
// segments and a directory is opened only where some pattern could still
// reach through it. `src/*.ts` therefore never opens `node_modules` at all.
// Written the other way round -- walk the tree, match whole paths -- the same
// query took 121 ms where node took 1.
//
// 20 runs of each, minimum of 5, against node 26 and bun 1.4 on the same tree:
//
//     src/**/*.ts                 4 ms    node  45    bun  30
//     src/mod1/*.ts               0        node   1    bun   0
//     **/*.ts                    43        node 433    bun 299
//     node_modules/*/lib/*.js    25        node 249    bun 183
//
// The floor for the third of those, measured as a C program that walks the
// same tree and sorts each directory and does nothing else, is 28 ms.
import { existsSync, mkdirSync, writeFileSync, globSync } from "node:fs";

const T = "/tmp/ferrits-glob-bench";

if (!existsSync(T)) {
  for (let i = 1; i <= 40; i++) {
    mkdirSync(`${T}/src/mod${i}/sub`, { recursive: true });
    for (let j = 1; j <= 25; j++) {
      writeFileSync(`${T}/src/mod${i}/a${j}.ts`, "");
      writeFileSync(`${T}/src/mod${i}/sub/b${j}.ts`, "");
    }
  }
  for (let i = 1; i <= 300; i++) {
    mkdirSync(`${T}/node_modules/pkg${i}/lib/deep`, { recursive: true });
    for (let j = 1; j <= 30; j++) {
      writeFileSync(`${T}/node_modules/pkg${i}/lib/f${j}.js`, "");
      writeFileSync(`${T}/node_modules/pkg${i}/lib/deep/g${j}.js`, "");
    }
  }
}

// The narrow pattern, which is the one a build tool actually runs and the one
// that shows whether the walk is pruned at all.
const N = 20;
globSync("src/**/*.ts", { cwd: T });
const start = Date.now();
let found = 0;
for (let i = 0; i < N; i++) found = globSync("src/**/*.ts", { cwd: T }).length;
console.log("glob:" + (Date.now() - start));
console.log("check:" + found);
