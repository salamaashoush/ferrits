import type { Renamed as Imported } from "./barrel.ts";
declare namespace Types { type Wrap<T> = { caller: T }; }
const value: Imported.Inner.Holder<string> = { data: { value: "imported" } };
console.log(value.data.value);
