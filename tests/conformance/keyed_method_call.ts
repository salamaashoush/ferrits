type Kind = "text" | "json" | "arrayBuffer";

class Greeter {
  hello(): string { return "hello"; }
  bye(): string { return "bye"; }
  count(): number { return 3; }
}

class Parsed {
  json<T = any>(): Promise<T> {
    return Promise.resolve(JSON.parse('{"name":"salama"}'));
  }
  text(): Promise<string> {
    return Promise.resolve("salama");
  }
}

function greet(g: Greeter, k: "hello" | "bye"): string {
  return g[k]();
}

function pick(g: Greeter, k: "hello" | "count"): string | number {
  return g[k]();
}

async function read(kind: Kind): Promise<string> {
  const req = new Request("http://example.com/", { method: "POST", body: '{"name":"salama"}' });
  const got = await req[kind]();
  if (got instanceof ArrayBuffer) return `bytes ${got.byteLength}`;
  return typeof got === "string" ? got : JSON.stringify(got);
}

async function main() {
  const g = new Greeter();
  console.log(greet(g, "hello"), greet(g, "bye"));
  console.log(pick(g, "hello"), pick(g, "count"));
  for (const k of ["text", "json", "arrayBuffer"] as const) {
    console.log(k, await read(k));
  }
  const res = new Response("salama");
  const one: "text" = "text";
  console.log(await res[one]());
  const parsed = new Parsed();
  for (const k of ["json", "text"] as const) {
    console.log(k, await parsed[k]());
  }
}

main();
export {};
