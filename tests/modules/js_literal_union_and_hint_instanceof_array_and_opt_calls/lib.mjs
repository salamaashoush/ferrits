export function pushTexture(list, image, dx) {
    list.push({
        action: "texture",
        data: { image, dx },
    });
}

export function wrapAnchor(anchor) {
    const opts = anchor && { defaultAnchor: anchor };
    return opts;
}

export function useWebGpu(c) {
    const ctx = c.getContext("webgpu");
    return ctx ? ctx.configure("ok") : "none";
}

export function checkArray(v) {
    return v instanceof Array;
}

export function makeSized(n) {
    const arr = new Array(n);
    return arr.length;
}

export function callOptional(hooks, fn) {
    return hooks.onDone(10) + fn(5);
}

export function makeKey(base, suffix) {
    let key = base + 1;
    if (suffix) {
        key = `${key}.${suffix}`;
    }
    return key;
}
