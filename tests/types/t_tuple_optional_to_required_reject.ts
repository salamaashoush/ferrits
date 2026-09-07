// tsc-rejects: TS2322
const optional: [number?] = [];
const required: [number | undefined] = optional;
