// A request's policy fields are the sets `lib.dom.d.ts` names, so another
// request's `RequestInit` can be built out of them: Hono's `cloneRawRequest`
// copies `cache`, `credentials`, `mode`, `redirect` and `referrerPolicy` across.
const raw = new Request("http://example.com/x", { redirect: "manual" });
const init: RequestInit = {
  cache: raw.cache,
  credentials: raw.credentials,
  mode: raw.mode,
  redirect: raw.redirect,
  referrerPolicy: raw.referrerPolicy,
};
const copy = new Request("http://example.com/y", init);
console.log(copy.cache, copy.credentials, copy.mode, copy.redirect, JSON.stringify(copy.referrerPolicy));
