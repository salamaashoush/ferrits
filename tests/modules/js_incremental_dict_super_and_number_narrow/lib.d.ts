export interface Attachment {
    view: string;
    loadOp?: string;
    clearValue?: number;
}

export interface Style {
    color: number;
    alpha: number;
}

export declare class Base {
    tag: string;
    constructor(tag?: string);
}

export declare class Child extends Base {
    extra: number;
    constructor(tag?: string);
}

export declare function extractChannel(v: number | string | { r: number }): number;
export declare function buildAttachment(view: string, clear: boolean): Attachment;
export declare function cloneStyle(s: Style | null): Style;
