// `globalThis.X` in a type names the global past a module's own `X`.
type Code = 200 | 404;
interface ResponseInit<T extends Code = Code> {
  headers?: Record<string, string>;
  status?: T;
}
const make = (body?: string, init?: globalThis.ResponseInit): Response => new Response(body, init);
const own: ResponseInit = { status: 404 };
const n: number = 201;
console.log(make("x", { status: n }).status, own.status);
export {};
