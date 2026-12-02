export declare class CacheBox {
    label?: string;
    private _cache;
    constructor(label?: string);
    put(key: string, val: any): void;
    get(key: string): any;
    hasLabel(): boolean;
    destroy(): void;
}

export declare const clampJs: (v: number, lo?: number, hi?: number) => number;
export declare function runColordStyle(): string;
