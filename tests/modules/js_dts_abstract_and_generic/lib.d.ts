export interface PoolItem {
    init?(data?: any): void;
    reset?(): void;
    [key: string]: any;
}

export type PoolItemCtor<T extends PoolItem> = new () => T;

export declare class Widget {
    label: string;
    value: number;
    init(data?: any): void;
}

export declare class MiniPool {
    private _map;
    private _seen;
    private _items;
    get<T extends PoolItem>(Ctor: PoolItemCtor<T>, data?: any): T;
    count(): number;
}

export declare abstract class BaseRunner {
    private _log;
    run(x: number): number;
    protected abstract compute(x: number): number;
    protected abstract get tag(): string;
    history(): any[];
}

export declare class DoubleRunner extends BaseRunner {
    protected compute(x: number): number;
    protected get tag(): string;
}
