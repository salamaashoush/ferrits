// A cache of body readers keyed by the reader's name, as Hono's request is:
// `Partial<Readers>` declares each entry as what the reader settles with, and
// what is stored there through a key is the reader's promise.
type Init = NonNullable<ConstructorParameters<typeof Response>[0]>;
type Readers = { json: any; text: string; arrayBuffer: ArrayBuffer; blob: Blob; formData: FormData };
class Req<P extends string = "/"> {
  path?: P;
  raw: Request;
  bodyCache: Partial<Readers> = {};
  constructor(body: string) {
    this.raw = new Request("http://example.com/", { method: "POST", body });
  }
  #cachedBody = (key: keyof Readers) => {
    const { bodyCache, raw } = this;
    const cachedBody = bodyCache[key];
    if (cachedBody) {
      return cachedBody;
    }
    for (const anyCachedKey in bodyCache) {
      return (bodyCache[anyCachedKey as keyof Readers] as Promise<Init>).then((body) => {
        if (anyCachedKey === "json") {
          body = JSON.stringify(body);
        }
        return new Response(body)[key]();
      });
    }
    return (bodyCache[key] = raw[key]());
  };
  json<T = any>(): Promise<T> {
    return this.#cachedBody("text").then((text: string) => JSON.parse(text));
  }
  text(): Promise<string> {
    return this.#cachedBody("text");
  }
  arrayBuffer(): Promise<ArrayBuffer> {
    return this.#cachedBody("arrayBuffer");
  }
  blob(): Promise<Blob> {
    return this.#cachedBody("blob");
  }
  formData(): Promise<FormData> {
    return this.#cachedBody("formData");
  }
}

const once = new Req('{"name":"salama"}');
console.log(await once.text(), await once.text());
const parsed = new Req('{"name":"ashoush"}');
const doc = await parsed.json<{ name: string }>();
console.log(doc.name, Object.keys(parsed.bodyCache));
const bytes = new Req("abc");
console.log((await bytes.arrayBuffer()).byteLength, (await bytes.text()).length);

const replay = async (req: Req): Promise<string> => {
  const cacheKey = (Object.keys(req.bodyCache) as Array<keyof Readers>)[0];
  if (!cacheKey) return "nothing cached";
  const body: Init = await req[cacheKey]();
  return typeof body === "string" ? body : "bytes";
};
console.log(await replay(once), await replay(bytes), await replay(new Req("x")));
export {};
