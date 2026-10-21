// A call on a union holding `Function` is untyped, as `tsc`'s is: each
// member is called with the arguments and takes what it declares.
type Next = () => Promise<void>;
async function run(mw: [[Function]][], i: number, next?: Next) {
  let handler;
  if (mw[i]) {
    handler = mw[i][0][0];
  } else {
    handler = (i === mw.length && next) || undefined;
  }
  if (handler) {
    const res = await handler("ctx", () => Promise.resolve());
    console.log("ran", res);
  }
}
run([[[(c: string) => `got ${c}`]]], 0).then(() => run([], 0, async () => { console.log("next"); }));
export {};
