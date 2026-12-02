export interface Instruction {
    id: string;
}

export interface IndexedItem {
    reset?(): void;
    [key: string]: any;
}

export declare class BaseWorker {
    factor: number;
    scale(x: number): number;
}

export type ExtendedWorker = BaseWorker & {
    bonus(x: number): number;
};

export declare class SubWorker extends BaseWorker {
    bonus(x: number): number;
}

export declare function acceptIndexed(item: IndexedItem): number;
export declare function processInstruction(inst: Instruction): string;
export declare function makeExtraInstruction(id: string, payload: number): Instruction;
export declare function fillPair(a: number, b: number, out?: number[] | Float32Array): number[] | Float32Array;
export declare function runWorker(w: ExtendedWorker, x: number): number;
