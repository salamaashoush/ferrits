export type Mode = "a" | "b";
export type Flag = 1 | 2;
export type TrueOnly = true;

export declare function optionalGlobalHook(): string | undefined;
export declare function freezeAndDefine(): { frozen: number[]; defined: number; props: number };
export declare function nullableHolderLifecycle(): string;
export declare function literalWidening(mode: Mode, flag: Flag, t: TrueOnly): string;
export declare function callLiteralWidening(s: string, n: number, b: boolean): string;
export declare function mutableNullLocal(items: string[]): string;
export declare function attachProtoPlugin(ctor: any): string;
