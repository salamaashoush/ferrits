export function checkGlobals(x) {
    const isHtml = Boolean(globalThis.HTMLCanvasElement && x instanceof HTMLCanvasElement);
    const hasHook = Boolean(globalThis.__NONEXISTENT_HOOK__);
    return isHtml + "," + hasHook;
}

export function readUnknown(u) {
    const { x, y } = u;
    return u.label + ":" + x + "," + y;
}

export function runLateFunc() {
    const entry = { offset: 4, func: null };
    entry.func = (v) => v + entry.offset;
    return entry.func(38);
}

export function addMaybe(a, b) {
    return a + b;
}
