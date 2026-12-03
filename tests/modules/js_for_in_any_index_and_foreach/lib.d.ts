export interface PipeMap {
    a: { tag: string };
}

export declare function collectKeys(u: unknown): string[];
export declare function sumArrayViaForIn(arr: number[]): number;
export declare function readPipe(pipes: PipeMap, key: string): string;
export declare function readRecordOpt(rec: Record<string, number>, key: string | undefined): number | undefined;
export declare function callMaybeNull(box: { greet(s: string): string } | null): string;
export declare function forEachAny(list: any): string[];
