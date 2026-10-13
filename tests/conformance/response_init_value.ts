// A `Response` init that is a value rather than written out at the call:
// held in a variable, handed through a parameter, chosen by a condition,
// spread from another and built up from locals. Its members are read as the
// standard reads them: the status as an `unsigned short` and held to 200
// through 599, the reason phrase to its grammar, and a status that says
// there is no body refused where there is one.
function show(label: string, r: Response): void {
  let line = `${label}: ${r.status} ${JSON.stringify(r.statusText)} ${r.ok}`;
  for (const [k, v] of r.headers) line += ` [${k}=${v}]`;
  console.log(line);
}
function attempt(label: string, make: () => Response): void {
  try {
    show(label, make());
  } catch (e) {
    console.log(`${label}: ${e instanceof Error ? `${e.name}: ${e.message}` : String(e)}`);
  }
}

function respond(body: string | null, init?: ResponseInit): Response {
  return new Response(body, init);
}

const held: ResponseInit = { status: 404, statusText: "Nope", headers: { "Content-Type": "text/html" } };
attempt("held", () => respond("gone", held));
attempt("none", () => respond("plain"));
attempt("undefined", () => respond("plain", undefined));
attempt("empty", () => respond("plain", {}));
attempt("no body", () => respond(null, { status: 204 }));

function conditional(found: boolean): Response {
  const init: ResponseInit = found ? { status: 200 } : { status: 404, statusText: "Not Found" };
  return new Response(found ? "here" : "missing", init);
}
attempt("found", () => conditional(true));
attempt("missing", () => conditional(false));

const base: ResponseInit = { status: 201, headers: { "x-base": "1" } };
attempt("spread", () => new Response("made", { ...base, statusText: "Made" }));
attempt("spread over", () => new Response("made", { ...base, status: 202 }));

const status = 418;
const headers: Record<string, string> = { "X-Tea": "pot", "content-type": "text/tea" };
const local = { status, headers };
attempt("local", () => new Response("short", local));
attempt("shorthand", () => new Response("short", { status, headers }));

for (const code of [99, 199, 600, 1000, 200.7, 599, 65936, -1, Number.NaN]) {
  const init: ResponseInit = { status: code };
  attempt(`status ${code}`, () => new Response("s", init));
  attempt(`written status ${code}`, () => new Response("s", { status: code }));
}
for (const code of [204, 205, 304]) {
  const init: ResponseInit = { status: code };
  attempt(`a body with ${code}`, () => new Response("s", init));
  attempt(`no body with ${code}`, () => new Response(null, init));
  attempt(`a written body with ${code}`, () => new Response("s", { status: code }));
}
for (const text of ["", "Fine", "a\tb", "café", "line\nbreak", "中"]) {
  const init: ResponseInit = { statusText: text };
  attempt(`text ${JSON.stringify(text)}`, () => new Response("t", init));
  attempt(`written text ${JSON.stringify(text)}`, () => new Response("t", { statusText: text }));
}

attempt("json", () => Response.json({ a: 1 }, held));
attempt("json spread", () => Response.json({ a: 1 }, { ...base, statusText: "Made" }));
attempt("json written", () => Response.json({ a: 1 }, { status: 202, statusText: "Taken", headers: { "x-a": "1" } }));
console.log(await Response.json({ status: 5, headers: "not an init" }, held).text());

export {};
