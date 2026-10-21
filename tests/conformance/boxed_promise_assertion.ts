// A promise read out of an `unknown` at a wider promise type settles with
// the value converted from the type that wrote it.
type Body = { json: any; text: string; arrayBuffer: ArrayBuffer };
type BodyCache = Partial<Body>;
async function main() {
  const bodyCache: BodyCache = {};
  const raw = new Request("http://example.com/", { method: "POST", body: "salama" });
  const k1 = "text" as keyof Body;
  bodyCache[k1] = raw[k1]();
  const key = "arrayBuffer" as keyof Body;
  for (const anyCachedKey in bodyCache) {
    const p = (bodyCache[anyCachedKey as keyof Body] as Promise<string | ArrayBuffer>);
    console.log("cast");
    const q = p.then((body) => {
      console.log("in then", typeof body);
      return new Response(body)[key]();
    });
    const r = await q;
    console.log("settled", r instanceof ArrayBuffer);
  }
}
main();
export {};
