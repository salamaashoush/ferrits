// A value `tsc` types as `any`, held here as a wider union, is read as the
// position's type with an assertion's test, and so is a callback's narrower
// reading of what a promise of `any` settles with.
type Typed<T> = { _data: T; _status: number };
type HandlerResponse<O> = Response | Typed<O> | Promise<Response | Typed<O>>;
type Handler<R extends HandlerResponse<any> = any> = (n: number) => R;
type Middleware<R extends HandlerResponse<any> = Response> = (n: number) => Promise<R | void>;
type H<R extends HandlerResponse<any> = any> = Handler<R> | Middleware<R>;
const notFound = (n: number): Response => new Response(`none ${n}`, { status: 404 });
function dispatch(h: H, n: number): Response | Promise<Response> {
  const res: ReturnType<H> = h(n);
  return res instanceof Promise
    ? res.then((resolved: Response | undefined) => resolved || notFound(n))
    : (res ?? notFound(n));
}
async function main() {
  const plain: H = (n) => new Response(`plain ${n}`);
  const later: H = async (n) => (n > 1 ? new Response(`later ${n}`) : undefined);
  const runs: [H, number][] = [[plain, 1], [later, 2], [later, 0]];
  for (const [h, n] of runs) {
    const r = await dispatch(h, n);
    console.log(r.status, await r.text());
  }
}
main();
export {};
