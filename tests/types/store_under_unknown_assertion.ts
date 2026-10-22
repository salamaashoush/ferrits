// A promise kept in a field typed as what it settles with, through
// `as unknown as`, which is how Hono caches a body being parsed: the field
// holds what was stored, and is read back as either.
type BodyCache = { form?: FormData; text?: string };
const cache: BodyCache = {};

async function load(): Promise<FormData> {
  const f = new FormData();
  f.append("name", "salama");
  return f;
}

async function read(): Promise<FormData> {
  if (cache.form) return await (cache.form as FormData | Promise<FormData>);
  const pending = load();
  cache.form = pending as unknown as FormData;
  return await pending;
}

console.log((await read()).get("name"), (await read()).get("name"), cache.form instanceof Promise);
export {};
