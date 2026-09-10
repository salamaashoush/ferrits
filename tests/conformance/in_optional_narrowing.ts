type OptionalEntry = { kind: "left"; value?: number } | { kind: "right"; other: number };
function optional(entry: OptionalEntry): number {
  if (!("value" in entry) && entry.kind === "left") return entry.value ?? 0;
  return 1;
}
console.log(optional({ kind: "left" }), optional({ kind: "left", value: undefined }), optional({ kind: "right", other: 2 }));

type RequiredEntry = { kind: "left"; value: number | undefined } | { kind: "right"; other: number };
function required(entry: RequiredEntry): number {
  if (!("value" in entry)) return entry.other;
  return entry.value ?? 3;
}
console.log(required({ kind: "left", value: undefined }), required({ kind: "right", other: 2 }));

type UnknownEntry = { kind: "left"; value?: unknown } | { kind: "right"; other: number };
function unknown(entry: UnknownEntry): string {
  if (!("value" in entry) && entry.kind === "left") return String(entry.value);
  return "present";
}
console.log(unknown({ kind: "left" }), unknown({ kind: "left", value: undefined }));

type RequiredUnknown = { kind: "left"; value: unknown } | { kind: "right"; other: number };
function requiredUnknown(entry: RequiredUnknown): number {
  if (!("value" in entry)) return entry.other;
  return 4;
}
console.log(requiredUnknown({ kind: "left", value: undefined }), requiredUnknown({ kind: "right", other: 2 }));

type Copy<T> = { [K in keyof T]: T[K] };
type CopiedEntry = ({ kind: "left" } & Copy<{ value?: number }>) | { kind: "right"; other: number };
function copied(entry: CopiedEntry): number {
  if (!("value" in entry) && entry.kind === "left") return entry.value ?? 5;
  return 6;
}
console.log(copied({ kind: "left" }), copied({ kind: "left", value: undefined }));

type PartialEntry = ({ kind: "left" } & Partial<{ value: number }>) | { kind: "right"; other: number };
function partial(entry: PartialEntry): number {
  if (!("value" in entry) && entry.kind === "left") return entry.value ?? 7;
  return 8;
}
console.log(partial({ kind: "left" }), partial({ kind: "left", value: undefined }));

type Flags<T> = { [K in keyof T]: boolean };
type FlagEntry = ({ kind: "left" } & Flags<{ value?: number }>) | { kind: "right"; other: number };
function flag(entry: FlagEntry): boolean {
  if (!("value" in entry) && entry.kind === "left") return entry.value ?? false;
  return true;
}
console.log(flag({ kind: "left" }), flag({ kind: "left", value: undefined }));

type AllRequired<T> = { [K in keyof T]-?: T[K] };
function requiredValues(value: Required<{ first: number | undefined; second: number | null }>, mapped: AllRequired<{ value: number | undefined }>): void {
  console.log(value.first, value.second, mapped.value);
}
requiredValues({ first: undefined, second: null }, { value: undefined });

function mixed(value: { present?: number } | (() => number)): number {
  if ("present" in value) return value.present ?? 0;
  if (typeof value === "function") return value();
  return value.present ?? -1;
}
console.log(mixed({}), mixed({ present: undefined }), mixed(() => 9));
