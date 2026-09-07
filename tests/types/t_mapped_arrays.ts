type Values<T extends ReadonlyArray<{ value: unknown }>> = {
  readonly [K in keyof T]: T[K]["value"]
};
type Optional<T> = { [K in keyof T]?: T[K] };
type RequiredValues<T> = { [K in keyof T]-?: T[K] };
type Indices<T> = { [K in keyof T]: K };
type Boxed<T> = { [K in keyof T]: { value: T[K] } };
const values: Values<Array<{ value: number }>> = [20, 22];
const boxes: Boxed<string[]> = [{ value: "mapped" }, { value: "array" }];
const indices: Indices<boolean[]> = [2, 4];
const optional: Optional<number[]> = [1, undefined];
const required: RequiredValues<Array<number | null | undefined>> = [null, 42];
const record: RequiredValues<{ value?: number | null }> = { value: null };
console.log(values.join(","), boxes.map(x => x.value).join(" "), indices.join(","));
console.log(optional.map(x => x === undefined ? "absent" : String(x)).join(","));
console.log(required.map(x => x === null ? "null" : String(x)).join(","), record.value);
const dictionary: RequiredValues<Record<string, number | undefined>> = { value: undefined };
const optionalDictionary: Optional<Record<string, number>> = { value: undefined };
console.log(dictionary.value, optionalDictionary.value);
