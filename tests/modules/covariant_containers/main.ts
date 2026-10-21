// A container handed where its declaration holds the same layouts as other
// types, `tsc` taking it by covariance: the body it reaches is compiled over
// what it was handed, so writes through it are seen and nothing is copied.
type StringBuffer = (string | Promise<string>)[];
const escapeToBuffer = (str: string, buffer: StringBuffer): void => {
  buffer[0] += str.replace(/</g, "&lt;");
};
let str = "<salama>";
const buf = [str];
escapeToBuffer("<ashoush>", buf);
str = buf[0];
console.log(str);

// A `Function` element takes the handlers it is handed.
type Ctx = { path: string; index: number };
type Handler = (c: Ctx, next: () => Promise<void>) => Promise<string | void>;
type Route = { path: string };
const compose = (middleware: [[Function, unknown], unknown][] | [[Function]][]) => {
  return async (c: Ctx): Promise<string[]> => {
    const out: string[] = [];
    const dispatch = async (i: number): Promise<void> => {
      if (middleware[i]) {
        c.index = i;
        const handler = middleware[i][0][0];
        const res = await handler(c, () => dispatch(i + 1));
        if (typeof res === "string") out.push(res);
      }
    };
    await dispatch(0);
    return out;
  };
};
const first: Handler = async (c, next) => {
  await next();
  return `first ${c.path}`;
};
const second: Handler = async (c) => `second ${c.index}`;
const matched: [[Handler, Route], Record<string, number>][] = [
  [[first, { path: "/" }], {}],
  [[second, { path: "/" }], { id: 1 }],
];
console.log(await compose(matched)({ path: "/salama", index: 0 }));
console.log(await compose([])({ path: "/ashoush", index: 0 }));

// A constructor's parameter, the field it is stored in and the getter
// answering the field are read as what every construction hands them.
type Result<T> = [[T, Record<string, number>][], string[]] | [[T, Record<string, string>][]];
class Req {
  #matchResult: Result<[unknown, Route]>;
  routeIndex = 0;
  constructor(matchResult: Result<[unknown, Route]> = [[]]) {
    this.#matchResult = matchResult;
  }
  param(key: string): string | undefined {
    const map = this.#matchResult[0][this.routeIndex]?.[1];
    if (!map) return undefined;
    const at = map[key];
    const stash = this.#matchResult[1];
    return stash ? stash[at as number] : (at as string);
  }
  get routes(): Route[] {
    return this.#matchResult[0].map(([[, route]]) => route);
  }
  get result(): Result<[unknown, Route]> {
    return this.#matchResult;
  }
}
type Named = (path: string) => string;
class Ctx2 {
  #matchResult: Result<[Named, Route]>;
  constructor(matchResult: Result<[Named, Route]>) {
    this.#matchResult = matchResult;
  }
  get req(): Req {
    return new Req(this.#matchResult);
  }
}
const named: Named = (p) => `named ${p}`;
const c = new Ctx2([[[[named, { path: "/user/:name" }], { name: 0 }]], ["salama"]]);
console.log(c.req.param("name"), c.req.routes, c.req.result[0].length, new Req().param("x"));
const d = new Ctx2([[[[named, { path: "/b" }], { id: "ashoush" }]]]);
console.log(d.req.param("id"));

// A result written on the binding's signature, returned at other layouts.
type Table<T> = Record<string, [T, number][] | null>;
const build: (names: string[]) => [Table<unknown>, number] = (names) => {
  const table: Table<string> = {};
  for (const name of names) table[name] = [[name, name.length]];
  return [table, names.length];
};
const [table, count] = build(["salama", "ashoush"]);
console.log(Object.keys(table), count, table.salama?.length);
export {};
