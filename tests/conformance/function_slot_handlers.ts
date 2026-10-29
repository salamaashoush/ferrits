// Handlers typed one way are kept in a list typed `Function` and in a union
// of two handler signatures, and called back through each: what goes under
// `Function` or under the other signature is an adapter over the handler,
// since a call through either passes its arguments differently.
type Ctx = { path: string; log: string[] };
type Next = () => Promise<void>;
type Handler = (c: Ctx, next: Next) => Promise<void>;
type Wide = (c: Ctx, next: Next) => Promise<string | void>;

function compose(middleware: [[Function, unknown], unknown][]) {
  return (c: Ctx) => {
    let index = -1;
    async function dispatch(i: number): Promise<Ctx> {
      if (i <= index) throw new Error("next() called multiple times");
      index = i;
      const entry = middleware[i];
      if (entry) {
        const handler: Function = entry[0][0];
        await handler(c, () => dispatch(i + 1));
      }
      return c;
    }
    return dispatch(0);
  };
}

const routes: [[Wide, string], number][] = [];
function use(first: string | Wide, ...handlers: Wide[]) {
  const all = typeof first === "string" ? handlers : [first, ...handlers];
  for (const h of all) routes.push([[h, typeof first === "string" ? first : "*"], routes.length]);
}

const outer: Handler = async (c, next) => {
  c.log.push("salama in");
  await next();
  c.log.push("salama out");
};
use(outer);
use("/x", async (c, next) => {
  c.log.push("ashoush " + c.path);
  await next();
  return "seen";
});

const done = await compose(routes)({ path: "/x", log: [] });
console.log(done.log.join(", "), routes.map(([[, p], i]) => `${p}:${i}`).join(" "));
export {};
