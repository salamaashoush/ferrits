import {
    collectEntries,
    parseAttrs,
    copyInto,
    asFloat32,
    collectRestore,
    MultiClamp,
} from "./lib.mjs";

const entries = collectEntries(["pos", "uv"]);
console.log("entries", entries.length, entries[0].arrayStride, entries[1].arrayStride);

const attrs = parseAttrs("f32,i32");
console.log("attrs", attrs.a0?.format, attrs.a1?.format);

class Box {
    x: number = 1;
}
const b = copyInto(new Box(), { x: 9 });
console.log("box", b.x);

const f = asFloat32(new Float32Array([1.5, 2.5]));
console.log("f32", f.length, f[0], f[1]);

const r = collectRestore(3);
console.log("restore", r);

const mc = new MultiClamp();
console.log("clamp", mc.run(0.5));
