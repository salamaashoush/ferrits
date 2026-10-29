// A callback node's declarations type with `NodeJS.ErrnoException` hands the
// same `Error` an annotation of it is, so the error goes on to a function
// that takes an `Error` as it is.
import * as dns from "node:dns";

function report(err: Error | null, what: string): void {
  console.log(what, err === null ? "no error" : err.message);
}

dns.lookup("127.0.0.1", (err, address, family) => {
  report(err, `${address} ${family}`);
});
dns.lookup("127.0.0.1", { all: true }, (err, addresses) => {
  report(err, addresses.map((a) => a.address).join(","));
});
