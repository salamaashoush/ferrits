// `const { f } = await import("./m.ts")` inside a function names what
// `import { f } from "./m.ts"` names.

async function run() {
  const { findRoot, metadataDir, VERSION } = await import("./lib.ts");
  const found = await findRoot("/a", false);
  console.log(found.dir, found.proofs, metadataDir("/s"), VERSION);
}
await run();
export {};
