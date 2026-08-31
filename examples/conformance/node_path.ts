// `node:path`, the POSIX half, against node's own algorithms.
//
// Every one of these is a case that separates a correct implementation from a
// plausible one. `join("/a", "b", "../c")` is `/a/c` and not `/a/b/../c`;
// `resolve("a", "b")` reaches the working directory and `join` does not;
// `basename(p, ".txt")` drops the suffix; `parse("/")` has `/` for its `dir`
// where `parse("x")` has the empty string. The first three were wrong here
// until this file was written, and the fourth is a quirk of node's own
// `startPart` that a fresh implementation would not arrive at.
import * as path from "node:path";

console.log(path.sep, path.delimiter);

console.log("join", JSON.stringify(path.join("/a", "b", "../c")));
console.log("join", JSON.stringify(path.join("a", "", "b")));
console.log("join", JSON.stringify(path.join("/a/", "/b/")));
console.log("join", JSON.stringify(path.join(".")));
console.log("join", JSON.stringify(path.join("a", "..")));
console.log("join", JSON.stringify(path.join("/foo/bar", "./baz")));
console.log("join", JSON.stringify(path.join("/foo/bar", "../../x")));
console.log("join", JSON.stringify(path.join("", "")));
console.log("join", JSON.stringify(path.join("/")));
console.log("join", JSON.stringify(path.join("..", "..")));
console.log("join", JSON.stringify(path.join("a/b/", "c")));
console.log("join", JSON.stringify(path.join("/a//b///c")));
console.log("join", JSON.stringify(path.join()));

// `resolve` is not `join`: a later absolute segment discards everything before
// it, and nothing absolute at all means the working directory. What is printed
// is the shape rather than the directory, which differs per machine.
console.log(path.resolve("/a", "b", "../c"));
console.log(path.resolve("/a", "/b", "c"));
console.log(path.resolve("/").length, path.isAbsolute(path.resolve("a", "b")));

const paths: string[] = [
  "/a/b/c.txt", "a/b/c", "", "/", ".", "..", "a.", ".x",
  "/x/.y/z.tar.gz", "//a//b//", "a/b/../c", "/a/b/c/", "....", "/..",
];
for (const p of paths) {
  console.log(
    JSON.stringify(p),
    JSON.stringify(path.normalize(p)),
    JSON.stringify(path.dirname(p)),
    JSON.stringify(path.basename(p)),
    JSON.stringify(path.extname(p)),
    path.isAbsolute(p),
    JSON.stringify(path.parse(p)),
  );
}

// The suffix form, which used to be declared and dropped.
console.log(JSON.stringify(path.basename("/x/y/file.txt", ".txt")));
console.log(JSON.stringify(path.basename("file.txt", ".txt")));
console.log(JSON.stringify(path.basename("file.txt", "txt")));
console.log(JSON.stringify(path.basename("/a/b/", "b")));

console.log("relative", JSON.stringify(path.relative("/a/b/c", "/a/b/d")));
console.log("relative", JSON.stringify(path.relative("/a/b", "/a/b/c/d")));
console.log("relative", JSON.stringify(path.relative("/a/b/c", "/a")));
console.log("relative", JSON.stringify(path.relative("/", "/a")));
console.log("relative", JSON.stringify(path.relative("/a", "/a")));
console.log("relative",
  JSON.stringify(path.relative("/data/orandea/test/aaa", "/data/orandea/impl/bbb")));

// `format` is `parse`'s inverse, and `dir === root` writes no separator.
console.log(JSON.stringify(path.format({ dir: "/a/b", base: "c.txt" })));
console.log(JSON.stringify(path.format({ root: "/", base: "c.txt" })));
console.log(JSON.stringify(path.format({ name: "c", ext: ".txt" })));
console.log(JSON.stringify(path.format({ name: "c", ext: "txt" })));
console.log(JSON.stringify(path.format({ dir: "/a", name: "c" })));
console.log(JSON.stringify(path.format(path.parse("/x/y/z.txt"))));

console.log(path.toNamespacedPath("/a/b"));
console.log(path.posix.join("/a", "b"), path.posix.sep, path.posix.isAbsolute("x"));

// A variadic member reached through a named import. Every argument has to be
// typed, and the ones past the declared parameters are exactly the ones a
// `zip` with that list does not reach: a variadic member declares none, so
// `join(a, b)` type-checked neither of them. What that costs is not only the
// check. An expression nobody typed has no type on its node, so a module-level
// `const` it reads is never marked as captured and the builder cannot find it.
const ROOT = "/srv";
function under(name?: string): string {
  return path.join(ROOT, name ?? "app", "bin");
}
console.log(under(), under("web"));
console.log(path.resolve(ROOT, "a", "..", "b"));
