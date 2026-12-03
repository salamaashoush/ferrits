let nextId = 10;
function makeId(key) {
    return key.length + nextId++;
}

export class Widget {
    constructor(options = {}) {
        this.destroyed = false;
        const merged = { ...Widget.defaultOptions, ...options };
        this.mode = merged.mode ?? "linear";
        this._cached = null;
    }
    _helper(v) {
        if (typeof v === "string") {
            return makeId(v);
        }
        return v;
    }
    compute(tag) {
        if (this._cached === null) {
            this._cached = this._helper(tag);
        }
        return this._cached;
    }
    reset() {
        this._cached = null;
    }
    getSize(out) {
        out || (out = {});
        out.width = 64;
        out.height = 32;
        return out;
    }
}
Widget.defaultOptions = {
    mode: "nearest",
};

const LIMIT = 0;
export function deadCompare(x) {
    if (LIMIT !== 0) {
        if (x > LIMIT) {
            return (LIMIT >> 1) + 1;
        }
    }
    return x * 2;
}

export function copyDefined(obj) {
    const out = {};
    for (const k in obj) {
        if (obj[k] !== void 0) {
            out[k] = obj[k];
        }
    }
    return out;
}

export function acceptModes(modes) {
    const copy = modes.slice();
    return acceptModesInner(copy);
}
function acceptModesInner(m) {
    return m.length;
}

export function readUnionKey(v, key) {
    return v[key];
}
