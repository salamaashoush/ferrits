// tsc-rejects: TS2322
namespace Model { export interface Row { count: number; } }
const wrong: Model.Row = { count: "wrong" };
console.log(wrong);
export {};
