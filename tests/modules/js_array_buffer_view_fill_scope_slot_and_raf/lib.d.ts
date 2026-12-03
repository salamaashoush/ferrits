export interface AttrInfo {
    location: number;
    format: string;
}

export declare function collectEntries(names: string[]): { arrayStride: number; stepMode: string }[];
export declare function parseAttrs(src: string): Record<string, AttrInfo>;
export declare function copyInto<T extends Record<string, any>>(target: T, src: Record<string, any>): T;
export declare function asFloat32(v: ArrayBufferView): Float32Array;
export declare function collectRestore(count: number): number;

export declare class MultiClamp {
    private _components;
    private _clamp;
    constructor();
    run(alpha: number): number;
}
