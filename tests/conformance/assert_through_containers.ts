// `x as T` where `T` is the narrower type, through an array, a record, an
// optional and a promise. A container whose slots hold the same word under
// both types stays the container it was, so a write through either name
// reaches the other; one whose slots hold something else is read into a new
// one, which nothing here can tell apart.
type Ok = { status: "ok"; value: number };
type Bad = { status: "bad"; reason: string };
type Pulled =
  | { bytes: Uint8Array[]; size: number; unframed?: boolean }
  | { streamed: Promise<number>; size: number };

function pick(n: number): Ok | Bad {
  return n > 0 ? { status: "ok", value: n } : { status: "bad", reason: "no" };
}

function pull(n: number): Pulled {
  return n ? { bytes: [new Uint8Array(n)], size: n } : { streamed: Promise.resolve(1), size: 0 };
}

function parse(text: string): Record<string, unknown> | undefined {
  if (text === "") return undefined;
  const v: unknown = JSON.parse(text);
  return typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : undefined;
}

async function find(n: number): Promise<{ name: string } | undefined> {
  return n > 0 ? { name: "n" + n } : undefined;
}

async function main(): Promise<void> {
  const maybe: (string | undefined)[] = ["a", "b"];
  const sure = maybe as string[];
  sure.push("c");
  console.log(maybe.length, sure.join(","));

  const nums: (number | undefined)[] = [1, 2, 3];
  const whole = nums as number[];
  whole.push(4);
  console.log(nums.length, whole.reduce((a, b) => a + b, 0));

  const nested: (string | undefined)[][] = [["a"], ["b", "c"]];
  console.log((nested as string[][]).flat().join(""));

  const flags: (boolean | undefined)[] = [true, false, true];
  console.log((flags as boolean[]).filter((f) => f).length);

  const absent: (string | undefined)[] | undefined = maybe.length > 0 ? ["x"] : undefined;
  console.log((absent as string[]).length);

  const outcomes: (Ok | Bad)[] = [pick(1), pick(2)];
  let total = 0;
  for (const outcome of outcomes as Ok[]) total += outcome.value;
  console.log(total, (pick(5) as Ok).value);

  const mixed: (number | string)[] = ["a", 1, 2, "b", 3, 4];
  const names = mixed.filter((_, i) => i % 3 === 0) as string[];
  console.log(names.join("+"));

  const wide: string | number | boolean = maybe.length > 0 ? "s" : 1;
  const narrow = wide as string | number;
  console.log(typeof narrow, narrow);

  console.log((pull(3) as { bytes: Uint8Array[] }).bytes.length);

  const times = parse('{"a":"x","b":"y"}') as Record<string, string> | undefined;
  const none = parse("") as Record<string, string> | undefined;
  console.log(times?.a, times?.b, none);

  const ages: Record<string, number | undefined> = { a: 1, b: 2 };
  const known = ages as Record<string, number>;
  known.c = 3;
  console.log(Object.keys(ages).join(","), known.a! + known.b! + known.c!);

  const found = find(1) as Promise<{ name: string }>;
  found.then((v) => console.log(v.name));
  const all = await Promise.all([find(2) as Promise<{ name: string }>, find(3) as Promise<{ name: string }>]);
  console.log(all.map((v) => v.name).join(","));
  console.log((await (find(4) as Promise<{ name: string }>)).name);
}

main();
