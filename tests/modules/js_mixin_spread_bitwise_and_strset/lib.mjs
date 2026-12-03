export class Widget {
    constructor(x) {
        this.x = x;
    }
    bump() {
        this.x += 1;
    }
    _double(v) {
        this.bump();
        return v * 2;
    }
}

export const widgetMixin = {
    compute(scale = 3) {
        return this._double(this.x) * scale;
    }
};

Object.assign(Widget.prototype, widgetMixin);

export function spreadAny(a, b) {
    return { ...a, ...b };
}

export function clearFlags(clear) {
    const c1 = (clear & 1) !== 0;
    const c2 = (clear & 2) !== 0;
    return c1 + "," + c2;
}

function rawMode(kind) {
    if (kind === 1) return "depth";
    if (kind === 2) return "sint";
    return "float";
}

export function pickMode(kind) {
    return rawMode(kind);
}
