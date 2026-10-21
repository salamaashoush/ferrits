// `ReturnType` of a union of functions is the union of what each answers.
type A = (n: number) => string;
type B = (n: number) => Promise<string | void>;
type H = A | B;
const handlers: H[] = [(n) => `a${n}`, async (n) => `b${n}`];
async function main() {
  for (const h of handlers) {
    let res: ReturnType<H>;
    res = h(1);
    console.log(res instanceof Promise ? await res : res);
  }
}
main();
export {};
