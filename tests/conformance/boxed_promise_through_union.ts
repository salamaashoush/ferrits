// A promise put under a union naming a promise of something wider, and the
// union boxed: awaiting the box reads what it settles with by the type that
// wrote it, which had read a `Response` as `null`.
type Typed = { data: number };
type Answer = Response | Typed | Promise<Response | Typed> | Promise<void>;
const handler = async (n: number) => new Response("salama " + n);
const held: (n: number) => Answer = handler;
const boxed: unknown = held(1);
const got = await boxed;
console.log(got instanceof Response ? await got.text() : String(got));
export {};
