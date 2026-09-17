// engine-lacks: browser a zone database, every zone reading UTC in a page
// bun-diverges: JavaScriptCore has its own legacy date grammar. The
// specification fixes one format and leaves the rest to the implementation, so
// `Dec 25` is the year 2001 in V8 and whatever the other engine says elsewhere.
// node is the reference the contract names.
//
// `Date.parse` and `new Date(string)`, which is V8's two-stage reader: the ISO
// format exactly, where a date alone is UTC and a date with a time is local,
// then the legacy grammar over whatever the first stage could not take. The
// list is each rule of both once, the ones that answer NaN included, because a
// reader that accepts more than node does is as wrong as one that accepts less.

const forms: string[] = [
  "2026-01-02",
  "2026-01",
  "2026",
  "2026-01-02T03:04",
  "2026-01-02T03:04:05",
  "2026-01-02T03:04:05.678",
  "2026-01-02T03:04:05.6",
  "2026-01-02T03:04:05.67891234",
  "2026-01-02T03:04:05Z",
  "2026-01-02T03:04:05.678Z",
  "2026-01-02T03:04:05+02:00",
  "2026-01-02T03:04:05-0530",
  "2026-01-02T24:00:00Z",
  "2026-01-02T24:00:01Z",
  "2026-01-02T25:00:00Z",
  "+012026-01-02T00:00:00Z",
  "-000001-01-01T00:00:00Z",
  "-000000-01-01T00:00:00Z",
  "2026-13-01",
  "2026-02-30",
  "2026-02-31T00:00:00Z",
  "2026-01-02 03:04:05",
  "2026-01-02 03:04:05Z",
  "2026-01-02 03:04:05 +0100",
  "2026-1-2",
  "2026/01/02",
  "2026/01/02 10:20",
  "01/02/2026",
  "1/2/26",
  "1/2/70",
  "12/25",
  "Dec 25",
  "Dec 25, 1995",
  "December 25, 1995",
  "25 Dec 1995",
  "25 December 1995 13:30",
  "Mon, 25 Dec 1995 13:30:00 GMT",
  "Mon, 25 Dec 1995 13:30:00 GMT+0200",
  "Mon Dec 25 1995 13:30:00 GMT+0200 (Central European Summer Time)",
  "Mon, 25 Dec 1995 13:30:00 +0430",
  "Dec 25 1995 1:30 PM",
  "Dec 25 1995 12:30 AM",
  "Dec 25 1995 12:30 PM",
  "Dec 25 1995 13:30 PM",
  "Dec 25 1995 10:30:15.250",
  "Dec 25 1995 10:30 EST",
  "Dec 25 1995 10:30 PDT",
  "Dec 25 1995 10:30 UTC",
  "Dec 25 1995 10:30 Z",
  "Dec 25 1995 10:30 GMT-8",
  "Dec 25 1995 10:30 GMT+5:30",
  "Thursday, January 1, 1970",
  "1995-Dec-25",
  "25-Dec-1995",
  "Dec-25-1995",
  "1.2.2026",
  "  2026-01-02  ",
  " 2026-01-02T00:00:00Z",
  "(comment) Dec 25 1995",
  "Dec 25 (a (nested) note) 1995",
  "Dec 25 1995 (unclosed",
  "2026-01-02T03:04:05z",
  "2026-01-02t03:04:05Z",
  "2026-01-02T3:04:05Z",
  "2026-01-02T03:04:05 Z",
  "20260102",
  "1995",
  "95",
  "0",
  "32",
  "",
  " ",
  "hello",
  "hello 2026",
  "hello2026",
  "2026 hello",
  "Dec",
  "Dec 32 1995",
  "Foo 25 1995",
  "10:30",
  "Jan 1 2000 10::30",
  "Jan 1 2000 10:30:",
  "Jan 1 2000 24:00",
  "Jan 1 2000 24:01",
  "Jan 1 2000 23:60",
  "Jan 1 2000 +5",
  "Jan 1 2000 10:30 +12345",
  "Jan 1 2000 10:30 -",
  "Jan 1 2000 10:30 )",
  "1 2 3 4",
  "275760-09-13",
  "+275760-09-13T00:00:00Z",
  "+275760-09-13T00:00:00.001Z",
  "-271821-04-20T00:00:00Z",
  "-271821-04-19T23:59:59.999Z",
  "Sept 5 2001",
  "Septiembre 5 2001",
  "Mayday 5 2001",
  "2001 5 May",
  "5 2001 May",
  "2026-01-02T03:04:05.000000123Z",
  "2026-01-02T03:04:05.0123456789123Z",
  "Tue Sep 15 2026 08:09:10 GMT+0000 (Coordinated Universal Time)",
  "Tue, 15 Sep 2026 08:09:10 GMT",
  "9/15/2026, 8:09:10 AM",
  "9/15/2026, 8:09:10 PM",
];
for (const s of forms) {
  console.log(JSON.stringify(s), Date.parse(s), new Date(s).getTime());
}
const d = new Date("2026-03-04T05:06:07.089Z");
console.log(d.toISOString(), d.getTime(), JSON.stringify(d));
const copy = new Date(d);
console.log(copy.getTime() === d.getTime(), copy === d);
const bad = new Date("nope");
console.log(bad.getTime(), isNaN(bad.getTime()));
function when(v: string | number | Date): number {
  return new Date(v).getTime();
}
console.log(when("1970-01-02"), when(86400000), when(new Date(5)));
const stamp: string | number = Math.random() < 2 ? "2000-01-01T00:00:00Z" : 5;
console.log(new Date(stamp).toISOString());
const text = JSON.stringify({ at: new Date(0) });
const back = JSON.parse(text) as { at: string };
console.log(new Date(back.at).getUTCFullYear());
