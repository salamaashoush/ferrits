// `(x as T).m()` over a union `T` is one member of calls the `m` of whatever
// `x` holds, as node does; an `async` method of a generic class's instance
// has its spawner; and a platform object converts to `[object Tag]`.
class Wrapped<T> {
  value: T;
  constructor(value: T) {
    this.value = value;
  }
  async text(): Promise<string> {
    return "wrapped " + String(this.value);
  }
}
async function read(source: Wrapped<string> | Response): Promise<string> {
  return await (source as Response).text();
}
console.log(await read(new Wrapped("salama")), await read(new Response("ashoush")));
console.log(await new Wrapped(7).text());

const fd = new FormData();
fd.append("f", new File(["x"], "a.txt"));
for (const v of [new Blob(["x"]), new File(["x"], "a"), new Headers(), new Response(""), new Request("http://example.com/"), fd]) {
  console.log(String(v), `${v}`);
}
console.log(String(new Map<string, number>()), String(new Set<number>()), String(Promise.resolve(1)), String(fd.get("f")));
export {};
