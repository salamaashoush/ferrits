export class Base {
    constructor(tag = "base") {
        this.tag = tag;
    }
}

export class Child extends Base {
    constructor() {
        super(...arguments);
        this.extra = 7;
    }
}

export function extractChannel(v) {
    if ((typeof v === "number" || v instanceof Number) && v >= 0 && v <= 0xffffff) {
        return (v >> 8) & 255;
    }
    return -1;
}

export function buildAttachment(view, clear) {
    let att;
    att = { view };
    if (clear) {
        att.loadOp = "clear";
        att["clearValue"] = 1;
    } else {
        att.loadOp = "load";
    }
    return att;
}

export function cloneStyle(s) {
    const out = { ...s };
    return out;
}
