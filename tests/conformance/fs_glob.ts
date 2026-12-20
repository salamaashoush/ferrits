// engine-lacks: browser a file system that holds a symlink, the one in a page being memory
// `fs.globSync` and `fs.glob`, which are node's walk over minimatch.
//
// Nothing below is sorted before it is printed, and that is the point of half
// of it: the order is the walk's and node's is deterministic. A directory's
// names arrive sorted, the directories found in one are stacked, and the last
// one stacked is walked first and all the way down. A walk that went level by
// level answers the same set on every line here and a different line.
//
// Everything is under a directory this makes and removes, and removes first
// in case an earlier run died holding it.
import * as fs from "node:fs";
import type { Dirent } from "node:fs";
import { join, relative } from "node:path";
import { tmpdir } from "node:os";

const base = join(tmpdir(), "ferrits-fs-glob");
fs.rmSync(base, { recursive: true, force: true });
for (const d of ["src/lib/deep", "src/gen", "docs", ".cache/tmp", "node_modules/pkg"]) {
  fs.mkdirSync(join(base, d), { recursive: true });
}
for (const f of [
  "readme.md", "main.ts", "a1.ts", "a2.ts", "b1.js", ".env",
  "src/index.ts", "src/util.js", "src/lib/one.ts", "src/lib/two.ts", "src/lib/deep/three.ts", "src/gen/out.js",
  "docs/guide.md", ".cache/tmp/x.ts", "node_modules/pkg/index.js",
]) {
  fs.writeFileSync(join(base, f), "");
}
fs.symlinkSync("src/lib", join(base, "linked"));

const glob = (pattern: string | string[]): void => {
  console.log(JSON.stringify(pattern), JSON.stringify(fs.globSync(pattern, { cwd: base })));
};

// One segment: `*` and `?` never cross a separator and never match a leading
// dot, which only a written one does.
glob("*");
glob("*.ts");
glob("?1.*");
glob("a?.ts");
glob(".*");
glob("src/*");
glob("src/*/");
// `**` is any number of segments, the directory itself among them, and it
// leaves a dotted name and a link's contents alone.
glob("**");
glob("**/*.ts");
glob("src/**");
glob("**/deep/**");
glob("**/");
glob("**/.*");
// A link is walked through where the pattern names it.
glob("linked/*");
glob("linked/**");
glob("*/one.ts");
// Braces are the patterns they stand for, in the order written, and a class
// is one character.
glob("*.{ts,md}");
glob("{src,docs}/*");
glob("{docs,src}/*");
glob("src/{lib,gen}/*.{ts,js}");
glob("a{1..2}.ts");
glob("[ab]*");
glob("[!a-m]*");
glob("[[:alpha:]][[:digit:]].*");
// Extglobs, which are minimatch's and not a shell's.
glob("!(*.ts)");
glob("+(a|b)[0-9].*");
glob("src/@(lib|gen)/*.ts");
glob("?(a)1.ts");
// `.` and `..` are read as a path reads them, and a backslash is a separator.
glob("./src/*.ts");
glob("src/../docs/*");
glob("src/lib/..");
glob("src\\*.ts");
glob("docs/");
glob("docs");
glob("main.ts/");
// Nothing to find.
glob("nothing/*");
glob("*.none");
glob("src/lib/deep/three.ts/*");
// Several patterns are one walk, each result once.
glob(["*.md", "src/*.ts", "*.md"]);
glob(["src/**/*.js", "**/*.js"]);
glob([]);
// A pattern that is a whole path answers whole paths.
console.log(JSON.stringify(fs.globSync(join(base, "docs/*")).map((p) => relative(base, p))));

// `exclude` as patterns: each is matched against the whole path, so one that
// names a directory keeps the walk out of it.
const without = (pattern: string, exclude: string[]): void => {
  console.log(JSON.stringify(pattern), "-", JSON.stringify(exclude), JSON.stringify(fs.globSync(pattern, { cwd: base, exclude })));
};
without("**/*.ts", ["src/lib/**"]);
without("**/*.ts", ["**/deep", "a*"]);
without("**", ["node_modules", "src", "*.md"]);
without("**", ["**/*.ts", "**/*.js"]);
without("*", []);

// `exclude` as a function: asked about each name `**` meets and about each
// directory before it is entered, in the order the walk meets them.
const asked: string[] = [];
console.log(JSON.stringify(fs.globSync("**/*.ts", {
  cwd: base,
  exclude: (name) => {
    asked.push(name);
    return name === "node_modules" || name === "deep";
  },
})));
console.log(JSON.stringify(asked));

// The same walk answering entries. A `Dirent` here is the one `readdir` made
// for the directory the entry was found in.
const show = (d: Dirent): string =>
  `${relative(base, d.parentPath) || "."}|${d.name}|${d.isDirectory() ? "dir" : d.isSymbolicLink() ? "link" : d.isFile() ? "file" : "other"}`;
console.log(JSON.stringify(fs.globSync("*", { cwd: base, withFileTypes: true }).map((d) => show(d))));
console.log(JSON.stringify(fs.globSync("src/**", { cwd: base, withFileTypes: true }).map((d) => show(d))));
console.log(JSON.stringify(fs.globSync("{linked,docs}/*", { cwd: base, withFileTypes: true, exclude: ["**/two.ts"] }).map((d) => show(d))));
const entries: string[] = [];
console.log(JSON.stringify(fs.globSync("**", {
  cwd: base,
  withFileTypes: true,
  exclude: (entry) => {
    entries.push(entry.name);
    return entry.isDirectory() && entry.name !== "src";
  },
}).map((d) => show(d))));
console.log(JSON.stringify(entries));

// A `cwd` written as a URL, and one that is not a file's.
console.log(JSON.stringify(fs.globSync("*", { cwd: new URL(`file://${base}/src/lib`) })));
try {
  fs.globSync("*", { cwd: new URL("https://example.com/src") });
} catch (e) {
  const err = e as NodeJS.ErrnoException;
  console.log(err.name, err.code, err.message);
}

// Whatever `exclude` throws is the call's own failure.
try {
  fs.globSync("**", { cwd: base, exclude: (name) => { if (name === "docs") throw new RangeError(`not ${name}`); return false; } });
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}

// The callback form: the same walk off the thread that asked, so the line
// after the call prints first.
fs.glob("**/*.md", { cwd: base }, (err, matches) => {
  console.log("callback", err, JSON.stringify(matches));
  fs.glob("src/*", { cwd: base, withFileTypes: true }, (err2, found) => {
    console.log("callback entries", err2, JSON.stringify(found.map((d) => show(d))));
    fs.glob(join(base, "*.js"), (err3, whole) => {
      console.log("callback whole", err3, JSON.stringify(whole.map((p) => relative(base, p))));
      fs.glob("**", { cwd: base, exclude: () => { throw new Error("no"); } }, (err4, never) => {
        console.log("callback failed", err4?.message, never === undefined);
        fs.rmSync(base, { recursive: true, force: true });
        console.log(fs.existsSync(base));
      });
    });
  });
});
console.log("asked");
