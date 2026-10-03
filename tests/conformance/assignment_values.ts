// An assignment is worth its right side, however much more the binding may
// hold, and `await` over a union holding a promise settles whichever member
// is there.
const heads = new Map<string, Promise<string | undefined>>();
async function readHead(file: string): Promise<string | undefined> {
  return file.length > 1 ? "#!" + file : undefined;
}
async function shim(file: string | undefined): Promise<string> {
  let head = file && heads.get(file);
  if (file && !head) heads.set(file, (head = readHead(file)));
  return `${file}:${await head}`;
}
function cachedOrRead(n: number): number | Promise<number> {
  return n % 2 ? n : Promise.resolve(n * 10);
}
function failing(fail: boolean): string | Promise<string> {
  return fail ? Promise.reject(new Error("gone")) : "here";
}
(async () => {
  console.log(await shim("ab"), await shim("ab"), await shim(""), await shim(undefined), heads.size);
  let n: number | string = "s";
  const doubled = (n = 21) * 2;
  console.log(doubled, n);
  let o: { a: number } | undefined;
  const got = (o = { a: 1 }).a;
  console.log(got, o);
  console.log(await cachedOrRead(3), await cachedOrRead(4));
  console.log(await failing(false));
  try {
    await failing(true);
  } catch (e) {
    console.log("caught", (e as Error).message);
  }
})();
