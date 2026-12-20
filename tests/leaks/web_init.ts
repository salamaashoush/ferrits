// Inits held in values, made and let go of again.
//
//   ./target/release/ferrits build --stats tests/leaks/web_init.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// An init written out at the call lays nothing out. One held in a value is
// read a member at a time, and each read makes something that has to go
// again: the header list an init's headers are filled into before the
// message takes them, the record an object of strings is copied into, the
// bytes a buffer or a form becomes, and the request a `Request` input's body
// moves into. The refusals matter as much, since each leaves by a throw past
// whatever the read had made so far.
type Entries = Headers | [string, string][] | Record<string, string>;
type Body = string | null | undefined | Uint8Array | Blob | ArrayBuffer | URLSearchParams;

const TURNS = Number(process.argv[2] ?? "500");
const enc = new TextEncoder();

function respond(body: Body, init?: ResponseInit): Response {
  return new Response(body, init);
}
function headed(entries?: Entries): Headers {
  return new Headers(entries);
}
function asked(input: string | URL | Request, init?: RequestInit): Request {
  return new Request(input, init);
}
function refused(make: () => number): number {
  try {
    return make();
  } catch (e) {
    return e instanceof Error ? e.message.length : 1;
  }
}

let sink = 0;
for (let i = 0; i < TURNS; i++) {
  const n = String(i);
  const record: Record<string, string> = { "X-Turn": n, "content-type": "text/x-" + n };
  const pairs: [string, string][] = [["Set-Cookie", "a=" + n], ["set-cookie", "b=" + n], ["x-dup", "one"], ["X-Dup", n]];
  const built = new Headers(pairs);
  const object = { "x-object": n, accept: "*/*" };

  const held: ResponseInit = { status: 201, statusText: "Made " + n, headers: record };
  sink += respond("body-" + n, held).status;
  sink += respond("body-" + n, { ...held, status: 202 }).statusText.length;
  sink += respond(enc.encode(n), { headers: pairs }).headers.get("x-dup")?.length ?? 0;
  sink += respond(new Blob([n]), { headers: built }).headers.getSetCookie().length;
  sink += respond(enc.encode(n).buffer, { headers: object }).headers.get("accept")?.length ?? 0;
  sink += respond(new URLSearchParams("turn=" + n)).headers.get("content-type")?.length ?? 0;
  sink += respond(null, i % 2 === 0 ? { status: 204 } : undefined).status;
  sink += (await respond(i % 3 === 0 ? undefined : "text-" + n, held).text()).length;
  sink += Response.json({ turn: i }, held).status;

  for (const entries of [record, pairs, built, undefined]) {
    let count = 0;
    for (const [k, v] of headed(entries)) count += k.length + v.length;
    sink += count;
  }
  sink += headed({ ...record, "x-more": n }).get("x-more")?.length ?? 0;

  const first = asked("http://example.com/" + n, { method: "post", headers: record, body: "first-" + n, cache: "no-store" });
  const second = asked(first, { headers: pairs, redirect: "manual" });
  sink += second.method.length + (await second.text()).length + (first.bodyUsed ? 1 : 0);
  const third = asked(second.url, { method: "PUT", body: enc.encode(n), keepalive: i % 2 === 0, signal: null });
  sink += (await asked(third, { body: new URLSearchParams("turn=" + n) }).text()).length;
  sink += asked(new URL("http://example.com/u" + n)).url.length;

  const outOfRange: ResponseInit = { status: 99 + (i % 2) };
  sink += refused(() => respond("r", outOfRange).status);
  const noBody: ResponseInit = { status: 204, headers: record };
  sink += refused(() => respond("r", noBody).status);
  const badText: ResponseInit = { statusText: "line\n" + n, headers: pairs };
  sink += refused(() => respond("r", badText).status);
  const badName: [string, string][] = [["ok", n], ["a b", n]];
  sink += refused(() => respond("r", { headers: badName }).status);
  sink += refused(() => headed(badName).has("ok") ? 1 : 0);
  const badMethod: RequestInit = { method: "a b " + n, headers: record };
  sink += refused(() => asked("http://example.com/", badMethod).method.length);
  const bodyOnGet: RequestInit = { headers: pairs, body: "x" + n };
  sink += refused(() => asked("http://example.com/", bodyOnGet).method.length);
  sink += refused(() => asked(first).method.length);
}
console.log(sink > 0);

export {};
