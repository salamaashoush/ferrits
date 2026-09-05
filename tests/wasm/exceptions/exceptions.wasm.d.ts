export function raise(kind: number): void;
export function byCode(kind: number): number;
export function byPair(kind: number): bigint;
export function anything(kind: number): number;
export function cleanup(kind: number): number;
export function unwound(): number;
export function outer(kind: number): number;
export function trapped(): number;
export const memory: { buffer: ArrayBuffer };
