// A parameter declared as a layout takes a builtin or a class carrying
// what it names, the callee compiled again for that value as it is for a
// wider layout: a `Response` reaches `{ headers: { get(name) } }`.
function retryAfter(response: { headers: { get(name: string): string | null } }): number {
  const raw = response.headers.get("retry-after");
  return raw === null ? 0 : Number(raw) * 1000;
}
const res = new Response("x", { headers: { "retry-after": "2" }, status: 429 });
console.log(retryAfter(res), retryAfter({ headers: { get: (n: string) => (n === "retry-after" ? "3" : null) } }));
class Fake { headers = new Headers(); }
console.log(retryAfter(new Fake()));
