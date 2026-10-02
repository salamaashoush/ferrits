// A callback whose one `return` tests a parameter proves what it tested,
// as tsc 5.5 infers it: `filter` keeps what the test admits and answers an
// array of that, for a written callback, a named function and an arrow
// whose body is the test alone.
export {};

interface Fetched {
  name: string;
  files: number;
}

function fetched(name: string): Fetched {
  return { name, files: name.length };
}

async function all(): Promise<Fetched[]> {
  const results = await Promise.all(
    ["a", "", "bc"].map(async (name) => {
      if (name === "") return undefined;
      return fetched(name);
    }),
  );
  return results.filter((result) => result !== undefined);
}

const kept = await all();
console.log(kept.map((f) => f.name + f.files).join(","));

const mixed: (string | number)[] = ["x", 1, "y", 2];
const strs: string[] = mixed.filter((v) => typeof v === "string");
console.log(strs.join("+"));

function isStr(v: string | number) {
  return typeof v === "string";
}
console.log(mixed.filter(isStr).map((s) => s.toUpperCase()).join(""));

// Not a predicate: the false branch still holds some strings.
function longStr(v: string | number) {
  return typeof v === "string" && v.length > 3;
}
console.log(mixed.filter(longStr).length);
