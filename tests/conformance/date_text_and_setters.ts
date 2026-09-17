// engine-lacks: browser a zone database, every zone reading UTC in a page
// bun-diverges: JavaScriptCore names the zone from the C library and V8 from
// ICU, so the text in the parentheses differs. node is the reference.
//
// The four English spellings of a date and every setter.
//
// `toString` ends in the zone's English long name, asked of the zone rather
// than of the instant and of an equivalent year this century for an instant
// outside 1970 to 2038, which is why a July in 1969 can read as summer time.
// The setters clamp nothing, and a local time the clocks repeat is the earlier
// of the two instants it names, which the last lines walk across both of a
// year's transitions.

const instants: number[] = [
  0,
  1,
  -1,
  819898200000,
  1767323045678,
  1790000000000,
  1782000000000,
  -62198755200000,
  -62167219200000,
  -2208988800000,
  253402300799999,
  253402300800000,
  8.64e15,
  -8.64e15,
  8.64e15 + 1,
  NaN,
  -14182940000,
  1679792400000,
  1698541200000,
];
for (const ms of instants) {
  const d = new Date(ms);
  console.log(ms, "|", d.toString(), "|", d.toDateString(), "|", d.toTimeString(), "|", d.toUTCString());
  console.log(String(d), `${d}`, "at " + d);
}
const d = new Date(2026, 0, 31, 10, 20, 30, 400);
const show = (label: string, returned: number): void => {
  console.log(label, returned, d.getTime(), d.toString());
};
show("setMonth(1)", d.setMonth(1));
show("setMonth(13, 5)", d.setMonth(13, 5));
show("setDate(0)", d.setDate(0));
show("setDate(-40)", d.setDate(-40));
show("setFullYear(2024)", d.setFullYear(2024));
show("setFullYear(2024, 1, 29)", d.setFullYear(2024, 1, 29));
show("setFullYear(99)", d.setFullYear(99));
show("setFullYear(2026, 5)", d.setFullYear(2026, 5));
show("setHours(25)", d.setHours(25));
show("setHours(1, 2)", d.setHours(1, 2));
show("setHours(1, 2, 3)", d.setHours(1, 2, 3));
show("setHours(1, 2, 3, 4)", d.setHours(1, 2, 3, 4));
show("setMinutes(90)", d.setMinutes(90));
show("setMinutes(5, 6, 7)", d.setMinutes(5, 6, 7));
show("setSeconds(-1)", d.setSeconds(-1));
show("setSeconds(8, 9)", d.setSeconds(8, 9));
show("setMilliseconds(1500)", d.setMilliseconds(1500));
show("setMilliseconds(1.9)", d.setMilliseconds(1.9));
show("setUTCFullYear(2030, 11, 31)", d.setUTCFullYear(2030, 11, 31));
show("setUTCMonth(0)", d.setUTCMonth(0));
show("setUTCMonth(2, 10)", d.setUTCMonth(2, 10));
show("setUTCDate(15)", d.setUTCDate(15));
show("setUTCHours(23, 59, 59, 999)", d.setUTCHours(23, 59, 59, 999));
show("setUTCMinutes(0, 0, 0)", d.setUTCMinutes(0, 0, 0));
show("setUTCSeconds(30, 1)", d.setUTCSeconds(30, 1));
show("setUTCMilliseconds(2)", d.setUTCMilliseconds(2));
show("setTime(86400000.7)", d.setTime(86400000.7));
show("setTime(-0.5)", d.setTime(-0.5));
console.log(Object.is(d.getTime(), 0), Object.is(d.getTime(), -0));
show("setMonth(NaN)", d.setMonth(NaN));
show("setHours(1)", d.setHours(1));
show("setFullYear(2000)", d.setFullYear(2000));
show("setTime(8.64e15)", d.setTime(8.64e15));
show("setMilliseconds(1)", d.setMilliseconds(1));
show("setFullYear(1e7)", d.setFullYear(1e7));
show("setFullYear(2001, 1e9)", d.setFullYear(2001, 1e9));
show("setFullYear(Infinity)", d.setFullYear(Infinity));
show("setTime(Infinity)", d.setTime(Infinity));
const spring = new Date(2026, 2, 29, 1, 30);
spring.setHours(2, 30);
console.log(spring.toString(), spring.getHours());
spring.setMonth(9, 25);
spring.setHours(2, 30);
console.log(spring.toString(), spring.getHours(), spring.getTimezoneOffset());
console.log(Date.UTC(1e300, 0), Date.UTC(2026, 1e300), Date.UTC(99, 0), Date.UTC(100, 0), Date.UTC(-1, 0), Date.UTC(2026, 0, 1, 0, 0, 0, 0.9));
console.log(new Date(1e300, 0).getTime(), new Date(12, 0).getFullYear(), new Date(275760, 8, 13).getTime(), new Date(275760, 8, 14).getTime());
const stamps = [new Date(86400000), new Date(0)];
stamps.sort((a, b) => a.getTime() - b.getTime());
console.log(stamps.map((s) => s.toUTCString()).join(" / "), [new Date(0)].join(","), [new Date(0)].toString().length > 10);
