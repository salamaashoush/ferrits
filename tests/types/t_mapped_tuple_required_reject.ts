// tsc-rejects: TS2322
type RequiredValues<T> = { [K in keyof T]-?: T[K] };
const missing: RequiredValues<[number | undefined]> = [];
