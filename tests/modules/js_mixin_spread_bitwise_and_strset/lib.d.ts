export type Mode = "depth" | "float" | "sint";

export declare class Widget {
    x: number;
    constructor(x: number);
    bump(): void;
    compute(scale?: number): number;
}

export declare const widgetMixin: Partial<Widget>;
export declare function spreadAny(a: any, b: any): Record<string, any>;
export declare function clearFlags(clear: boolean | number): string;
export declare function pickMode(kind: number): Mode;
