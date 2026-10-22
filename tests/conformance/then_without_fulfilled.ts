// `then(undefined, g)` passes the value through and handles a rejection,
// which is `catch(g)` written the long way, and how node's own code writes it.
const ok = Promise.resolve(5).then(undefined, () => -1);
const bad = Promise.reject(new Error("no")).then(null, (e: unknown) => (e as Error).message.length);
ok.then((v) => console.log("ok", v));
bad.then((v) => console.log("bad", v));
