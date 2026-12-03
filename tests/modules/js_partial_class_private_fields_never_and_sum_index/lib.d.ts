export type Mode = "nearest" | "linear";

export interface Size {
    width: number;
    height: number;
}

export interface WidgetOptions extends Partial<Widget> {
    mode?: Mode;
}

export declare class Widget {
    mode: Mode;
    destroyed: boolean;
    private _cached;
    private _helper;
    static defaultOptions: WidgetOptions;
    constructor(options?: WidgetOptions);
    compute(tag: string): number;
    reset(): void;
    getSize(out?: Size): Size;
}

export declare function deadCompare(x: number): number;
export declare function copyDefined<T extends Record<string, any>>(obj: T): T;
export declare function acceptModes(modes: Mode[]): number;
export declare function readUnionKey(v: { a: number } | { b: string }, key: string): any;
