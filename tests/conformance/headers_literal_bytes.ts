// Header names and values a program wrote as literals are the same bytes
// for as long as the program runs, and a list holding them survives every
// operation that replaces, joins, copies or removes a row, next to rows whose
// bytes were built at run time.
const rows = (headers: Headers): string[] => {
  const out: string[] = []
  for (const [name, value] of headers) out.push(`${name}=${value}`)
  return out
}
const built = ["x-", "salama"].join("")
const h = new Headers()
h.set("Content-Type", "application/json")
h.set(built, `v-${built.length}`)
h.append("Accept", "text/html")
h.append("accept", "application/json")
h.append("Set-Cookie", "a=1")
h.append("set-cookie", `b=${built}`)
const copy = new Headers(h)
h.set("content-type", "text/plain")
h.set("X-Salama", "ashoush")
h.delete("accept")
console.log(rows(h), rows(copy))
const res = new Response("{}", { headers: copy })
const req = new Request("http://localhost/", { headers: h, method: "POST", body: "x" })
const cloned = res.clone()
copy.delete("content-type")
console.log(res.headers.get("content-type"), cloned.headers.get("accept"), req.headers.get("x-salama"), rows(copy).length)
console.log(new Response("plain").headers.get("content-type"), new Response("{}", { headers: { "Content-Type": "application/json" } }).headers.get("content-type"))
console.log(req.method, new Request("http://localhost/", { method: "delete" }).method, new Request("http://localhost/", { method: "PATCH" }).method)
const record = new Response("x", { headers: { "Content-Type": "application/json", "X-Pad": "  padded  ", "X-Lead": "  lead", [built]: `${built}!` } })
console.log(rows(record.headers), record.headers.get("x-pad"), record.headers.get("x-lead"))
