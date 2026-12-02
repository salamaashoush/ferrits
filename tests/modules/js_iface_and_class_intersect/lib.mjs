export class BaseWorker {
    constructor() {
        this.factor = 3;
    }
    scale(x) {
        return x * this.factor;
    }
}

export class SubWorker extends BaseWorker {
    bonus(x) {
        return x + 10;
    }
}

export function acceptIndexed(item) {
    return item.factor;
}

export function makeExtraInstruction(id, payload) {
    const inst = { id, payload, tag: "init" };
    return inst;
}

export function processInstruction(inst) {
    const before = inst.payload;
    inst.tag = "done";
    return inst.id + ":" + before + ":" + inst.tag;
}

export function fillPair(a, b, out) {
    out || (out = []);
    out[0] = a;
    out[1] = b;
    return out;
}

export function runWorker(w, x) {
    return w.scale(x) + w.bonus(x);
}
