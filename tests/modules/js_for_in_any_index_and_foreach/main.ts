import {
    collectKeys,
    sumArrayViaForIn,
    readPipe,
    readRecordOpt,
    callMaybeNull,
    forEachAny,
} from "./lib.mjs";

const obj = { alpha: 1, beta: 2 };
console.log("keys:" + collectKeys(obj).join(","));
console.log("sum:" + sumArrayViaForIn([10, 20, 30]));
const pipes = { a: { tag: "first" }, b: { tag: "second" } };
console.log("pipes:" + readPipe(pipes, "a") + "," + readPipe(pipes, "b") + "," + readPipe(pipes, "c"));
const rec: Record<string, number> = { ok: 7, undefined: 99 };
console.log("rec:" + readRecordOpt(rec, "ok") + "," + readRecordOpt(rec, undefined));
console.log("nullish:" + callMaybeNull({ greet: (s: string) => "hi " + s }));
// Box multiple collection types into `any` to force multi-holder callback dispatch.
const s = new Set<string>(["s1", "s2"]);
const a: number[] = [1, 2, 3];
console.log("each1:" + forEachAny(a).join(","));
console.log("each2:" + forEachAny(s).join(","));
