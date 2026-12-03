export function collectEntries(names) {
    const out = [];
    names.forEach((name) => {
        const entry = {
            arrayStride: name.length * 4,
            stepMode: "vertex",
        };
        out.push(entry);
    });
    return out;
}

const FORMATS = { f32: "float32", i32: "sint32" };
function parseInner(src, results) {
    const parts = src.split(",");
    for (let i = 0; i < parts.length; i++) {
        const fmt = FORMATS[parts[i]] ?? "float32";
        results[`a${i}`] = { location: i, format: fmt };
    }
}
export function parseAttrs(src) {
    const results = {};
    parseInner(src, results);
    return results;
}

export function copyInto(target, src) {
    for (const k in src) {
        target[k] = src[k];
    }
    return target;
}

export function asFloat32(v) {
    return v;
}

export function collectRestore(count) {
    let restoreList;
    for (let i = 0; i < count; i++) {
        (restoreList ?? (restoreList = [])).push(i * 2);
    }
    let total = 0;
    if (restoreList) {
        for (const x of restoreList) total += x;
    }
    return total;
}

export class MultiClamp {
    constructor() {
        this._components = new Float32Array(2);
        this._components[0] = 0.25;
        this._components[1] = 0.75;
    }
    _clamp(v) {
        if (typeof v === "number") {
            return v < 0 ? 0 : v > 1 ? 1 : v;
        }
        return v;
    }
    run(alpha) {
        const a = this._clamp(alpha);
        const c = this._clamp(this._components);
        return Math.round((a + c[0] + c[1]) * 100);
    }
}
