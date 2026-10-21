// A field written through a key `tsc` types as `any` holds what is stored,
// whatever it declares, and a method called on what `tsc` types as `any`
// is the method of whatever the value is.
type Body = {
  json: any;
  text: string;
  arrayBuffer: ArrayBuffer;
};
type BodyCache = Partial<Body>;

class CachedRequest {
  raw: Request;
  bodyCache: BodyCache = {};
  constructor(raw: Request) {
    this.raw = raw;
  }

  #cachedBody = (key: keyof Body) => {
    const { bodyCache, raw } = this;
    const cachedBody = bodyCache[key];
    if (cachedBody) {
      return cachedBody;
    }
    for (const anyCachedKey in bodyCache) {
      return (bodyCache[anyCachedKey as keyof Body] as Promise<string | ArrayBuffer>).then((body) => {
        if (anyCachedKey === "json") {
          body = JSON.stringify(body);
        }
        return new Response(body)[key]();
      });
    }
    return (bodyCache[key] = raw[key]());
  };

  text(): Promise<string> {
    return this.#cachedBody("text");
  }

  length(): Promise<number> {
    return this.#cachedBody("text").then((text: string) => text.length);
  }

  bytes(): Promise<number> {
    return this.#cachedBody("arrayBuffer").then((buffer: ArrayBuffer) => buffer.byteLength);
  }
}

async function main() {
  const req = new CachedRequest(
    new Request("http://example.com/", { method: "POST", body: '{"name":"salama"}' }),
  );
  console.log(await req.text());
  console.log(await req.length());
  console.log(await req.bytes());
  console.log(Object.keys(req.bodyCache));
}

main();
export {};
