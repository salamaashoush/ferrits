// `EventSource` in a page, which is this runtime's own over the page's
// `fetch`.
//
// `runtime/eventsource.c` reaches no socket: it is `fetch` with an `Accept`,
// the event-stream parser over the body as it arrives, and a reconnect. A
// page has `fetch`, so the unit links as it stands and a source here behaves
// as it does natively, named events reaching the `message` listener with
// their name, which is the divergence `docs/design/contract.md` records for
// every target. The gate starts `net_server.ts` first and hands this the
// port; the stream is cross-origin, which is the browser's rule and not this
// runtime's, and the server answers it.

const port = process.argv[2] ?? "0";

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

const es = new EventSource(`http://127.0.0.1:${port}/events`);
check("a new source is connecting", `${es.readyState}`, "0");

const seen: string[] = [];
await new Promise<void>((resolve) => {
  es.on("open", () => {
    check("open", `${es.readyState}`, "1");
  });
  es.on("message", (data, type, id) => {
    seen.push(`${type}:${JSON.stringify(data)}:${id}`);
    if (seen.length === 3) {
      es.close();
      resolve();
    }
  });
  es.on("error", () => {
    check("the stream did not end early", "ended", "open");
    resolve();
  });
});

check("three events, one named, two with ids", seen.join(" "), 'message:"plain": tick:"one\\ntwo":7 message:"last":8');
check("closed, remembering the last id", `${es.readyState} ${es.lastEventId}`, "2 8");

console.log(failures === 0 ? "\nevents: ok" : `\nevents: ${failures} failed`);
if (failures > 0) process.exit(1);
