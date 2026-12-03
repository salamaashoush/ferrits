import {
    pushTexture,
    wrapAnchor,
    useWebGpu,
    checkArray,
    makeSized,
    callOptional,
    makeKey,
    type Instruction,
    type CanvasLike,
} from "./lib.mjs";

const list: Instruction[] = [];
pushTexture(list, "hero.png", 12);
console.log("inst", list.length, list[0].action);

const a1 = wrapAnchor({ x: 3, y: 4 });
const a2 = wrapAnchor(undefined);
console.log("anchor", a1?.defaultAnchor.x, a1?.defaultAnchor.y, a2 === undefined);

class FakeGpuCtx {
    configure(tag: string): string {
        return `gpu:${tag}`;
    }
}
class Fake2dCtx {
    draw2d(): string {
        return "2d";
    }
}
const canvas: CanvasLike = {
    getContext(id: string): FakeGpuCtx | Fake2dCtx | null {
        if (id === "webgpu") {
            return new FakeGpuCtx();
        }
        return new Fake2dCtx();
    },
};
console.log("ctx", useWebGpu(canvas));

console.log("arr", checkArray([1, 2]), checkArray({ x: 1 }), checkArray("hi"));
console.log("sized", makeSized(4));
console.log("opt", callOptional({ onDone: (v) => v * 2 }, (x) => x + 1));
console.log("key", makeKey(7), makeKey(7, "mip"));
