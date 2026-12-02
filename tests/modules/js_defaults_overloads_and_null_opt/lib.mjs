export class CacheBox {
    constructor(label) {
        this.label = label;
        this._cache = {};
    }
    put(key, val) {
        this._cache[key] = val;
    }
    get(key) {
        return this._cache[key];
    }
    hasLabel() {
        return Boolean(this.label);
    }
    destroy() {
        this.label = null;
    }
}

export const clampJs = function (v, lo, hi) {
    void 0 === lo && (lo = 0);
    void 0 === hi && (hi = 1);
    return v < lo ? lo : v > hi ? hi : v;
};

export function runColordStyle() {
    const fn = function (v, lo, hi) {
        void 0 === lo && (lo = 0);
        void 0 === hi && (hi = 10);
        return v < lo ? lo : v > hi ? hi : v;
    };
    return fn(5) + "," + fn(-3, 0) + "," + fn(25, 0, 20);
}
