import { target, feature } from "ferrits:build";
import * as os from "node:os";

if (target.environment !== "browser" || target.arch !== "wasm32") {
  const { desktop } = await import("./desktop-only.ts");
  desktop();
}

if (Ferrits.build.target.environment !== "browser") throw new Error("global target");
if (target.pointerWidth !== 32 || target.endian !== "little") throw new Error("layout");
if (process.platform !== "wasi" || process.arch !== "wasm32") throw new Error("process target");
if (os.platform() !== process.platform || os.arch() !== process.arch) throw new Error("runtime target");
if (!feature("physics") || !Ferrits.build.feature("physics")) throw new Error("feature selection");
if (typeof Ferrits !== "object" || typeof Ferrits.build.feature !== "function") throw new Error("namespace");
if (!target.hasFeature("simd128") || !Ferrits.build.target.hasFeature("simd128")) throw new Error("SIMD target");
if (!target.hasFeature("exception-handling")) throw new Error("exception target");
console.log("configuration: ok");
