// tsc-rejects: TS2322
type Values<T extends ReadonlyArray<{ value: unknown }>> = { [K in keyof T]: T[K]["value"] };
const invalid: Values<Array<{ value: number }>> = ["wrong"];
