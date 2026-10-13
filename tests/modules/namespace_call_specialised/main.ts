// A function reached through a module's namespace, handed a layout that
// merely contains the one its parameter declares.
//
// A call by the function's own name compiles it again for the layout it was
// handed. One through `lib.names(project)` or `(await import("./m")).f(x)`
// read the declared signature alone and refused the wider value.
import type { RootManifest } from "./newer.ts";
import { names as direct } from "./newer.ts";
interface Workspace { dir: string; manifest: RootManifest; extra: number }
interface Project { root: string; manifest: RootManifest; workspaces: Workspace[] }
const project: Project = { root: "/", manifest: { name: "root" }, workspaces: [{ dir: "a", manifest: { name: "a" }, extra: 1 }, { dir: "b", manifest: {}, extra: 2 }] };
console.log(direct(project));
console.log((await import("./newer.ts")).names(project));
const lib = await import("./newer.ts");
console.log(lib.names(project));
