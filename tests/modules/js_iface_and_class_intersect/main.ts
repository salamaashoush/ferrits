import {
    SubWorker,
    acceptIndexed,
    makeExtraInstruction,
    processInstruction,
    fillPair,
    runWorker,
} from "./lib.mjs";

const w = new SubWorker();
console.log("indexed:" + acceptIndexed(w));
console.log("worker:" + runWorker(w, 5));

const inst = makeExtraInstruction("draw", 77);
console.log("inst:" + processInstruction(inst));

const arr = fillPair(10, 20);
console.log("arr:" + arr[0] + "," + arr[1] + "," + arr.length);

const f32 = new Float32Array(2);
const outF32 = fillPair(1.5, 2.5, f32);
console.log("f32:" + outF32[0] + "," + outF32[1] + "," + f32[0] + "," + f32[1]);
