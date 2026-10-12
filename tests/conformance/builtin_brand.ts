// An object type joined to a value the runtime lays out says something to
// the types alone: no response holds `_data`, and the value is the response.
type Typed<T, F extends string = "json"> = { _data: T; _format: F };

function respond<T>(data: T, status = 200): Response & Typed<T> {
  return new Response(JSON.stringify(data), { status }) as Response & Typed<T>;
}
function plain(text: string): Response & Typed<string, "text"> {
  return new Response(text) as Response & Typed<string, "text">;
}

type Handled = Response | Promise<Response>;
function handle(path: string): Handled {
  return path === "/" ? plain("home") : respond({ path }, 404);
}

type Stamp = Date & { readonly __stamp: "utc" };
function stamp(ms: number): Stamp {
  return new Date(ms) as Stamp;
}

async function main(): Promise<void> {
  const found = respond({ ok: true });
  console.log(found.status, found instanceof Response, found.headers.get("content-type"));
  console.log(await found.text());
  for (const path of ["/", "/missing"]) {
    const answer = await handle(path);
    console.log(path, answer.status, await answer.text());
  }
  const when = stamp(0);
  console.log(when.toISOString(), when.getTime() + 1);
}
main();
