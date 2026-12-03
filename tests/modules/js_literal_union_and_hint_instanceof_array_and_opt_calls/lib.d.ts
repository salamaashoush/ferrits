export interface FillData {
    style: number;
    path: string;
}

export interface TextureData {
    image: string;
    dx: number;
}

export type Instruction =
    | { action: "fill"; data: FillData }
    | { action: "texture"; data: TextureData };

export interface Anchor {
    x: number;
    y: number;
}

export interface CanvasLike {
    getContext(id: "2d"): { draw2d(): string } | null;
    getContext(id: "webgpu"): { configure(tag: string): string } | null;
}

export interface OptionalHooks {
    onDone?: (v: number) => number;
}

export declare function pushTexture(list: Instruction[], image: string, dx: number): void;
export declare function wrapAnchor(anchor: Anchor | undefined): { defaultAnchor: Anchor } | undefined;
export declare function useWebGpu(c: CanvasLike): string;
export declare function checkArray(v: number[] | { x: number } | string): boolean;
export declare function makeSized(n: any): number;
export declare function callOptional(hooks: OptionalHooks, fn: ((x: number) => number) | null): number;
export declare function makeKey(base: number, suffix?: string): number | string;
