export function collectKeys(u) {
    const out = [];
    for (const k in u) {
        out.push(k);
    }
    return out;
}

export function sumArrayViaForIn(arr) {
    let total = 0;
    for (const i in arr) {
        total += arr[i];
    }
    return total;
}

export function readPipe(pipes, key) {
    const p = pipes[key];
    return p ? p.tag : "none";
}

export function readRecordOpt(rec, key) {
    return rec[key];
}

export function callMaybeNull(box) {
    return box.greet("world");
}

export function forEachAny(list) {
    const out = [];
    list.forEach((item) => {
        out.push(String(item));
    });
    return out;
}
