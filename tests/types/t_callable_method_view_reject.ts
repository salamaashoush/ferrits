// tsc-rejects: TS2322
interface OptionalReader { read?(): unknown; }
const invalid: OptionalReader = Object.assign((): number => 1, { read: 42 });
