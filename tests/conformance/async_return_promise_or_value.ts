// `return x` out of an `async` body where `x` may be a promise or a value.
const handle = (fail: boolean): Response | Promise<Response> =>
  fail ? Promise.resolve(new Response("failed", { status: 500 })) : new Response("ok");
function run(n: number) {
  return (async () => {
    try {
      if (n > 1) throw new Error("big");
      return new Response(`n=${n}`);
    } catch {
      return handle(n > 5);
    }
  })();
}
async function main() {
  for (const n of [1, 2, 9]) {
    const r = await run(n);
    console.log(r.status, await r.text());
  }
}
main();
export {};
