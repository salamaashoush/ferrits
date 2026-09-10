type Entry = { kind: "left"; value?: unknown } | { kind: "right"; other: number };

function inspect(entry: Entry, key: string): void {
  console.log(key in entry, Object.hasOwn(entry, key));
}

inspect({ kind: "left" }, "value");
inspect({ kind: "left", value: undefined }, "value");
inspect({ kind: "right", other: 1 }, "value");
inspect({ kind: "right", other: 1 }, "other");
inspect({ kind: "left" }, "toString");

function literal(entry: Entry): boolean { return "value" in entry; }
console.log(literal({ kind: "left" }), literal({ kind: "left", value: undefined }));

type Target = { stored?: number } | (() => number);
function mixed(target: Target, key: string): void {
  console.log(key in target, Object.hasOwn(target, key));
}
mixed({}, "stored");
mixed({ stored: undefined }, "stored");
mixed(() => 3, "name");
mixed(() => 3, "call");
mixed({ stored: 1 }, "call");

function indexed(entry: { kind: "empty"; 0?: number } | { kind: "full"; 0: number }, key: string | number): void {
  console.log(key in entry);
}
indexed({ kind: "empty" }, 0);
indexed({ kind: "empty", 0: undefined }, "0");
indexed({ kind: "full", 0: 2 }, -0);
indexed({ kind: "full", 0: 2 }, "00");
