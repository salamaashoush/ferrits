// What `Temporal` still holds once an expression is over.
//
//   ./target/release/tsllvm --stats examples/leaks/temporal.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `live=` has to be the same at both sizes.
//
// Every class here is an ordinary program class, so what this holds against is
// the reference counting rather than anything the surface does: a turn builds
// a date, a time, a duration and the strings they format to, and a chain like
// `a.add(d).until(b)` drops the value in the middle of it. The `bigint` an
// `Instant` carries is the counted one to watch, being a pointer where every
// other field of this surface is a number.
//
// `ZonedDateTime` adds two more: a `Zone` held in a module-level map, which is
// meant to stay and would grow without bound if it were rebuilt per turn, and
// the wall clock each value computes once and caches in a field.

const turns = Number(process.argv[2] ?? "20000");
let acc = 0;

for (let n = 0; n < turns; n++) {
  const date = Temporal.PlainDate.from({ year: 2000 + (n % 60), month: 1 + (n % 12), day: 1 + (n % 28) });
  const later = date.add({ years: 1, months: 7, days: 20 });
  acc += date.until(later, { largestUnit: "month" }).months;
  acc += date.toString().length + later.toPlainYearMonth().toString().length;
  acc += date.with({ day: 1 }).dayOfWeek;

  const time = Temporal.PlainTime.from({ hour: n % 24, minute: n % 60, nanosecond: n % 1000 });
  acc += time.add({ minutes: 95 }).round({ smallestUnit: "second" }).toString().length;

  const stamp = date.toPlainDateTime(time);
  acc += stamp.until(stamp.add({ days: 3, hours: 4 })).toString().length;

  const instant = Temporal.Instant.fromEpochMilliseconds(1700000000000 + n);
  acc += instant.add({ hours: 1 }).toString().length;
  acc += Number(instant.epochNanoseconds % 7n);

  const span = Temporal.Duration.from({ days: n % 30, minutes: n % 60 });
  acc += span.total("minutes") > 0 ? 1 : 0;
  acc += span.round({ smallestUnit: "hours" }).toString().length;

  // A zone is parsed once and held in a module-level map, so what this holds
  // against is everything downstream of it: the wall clock each reading
  // computes lazily, the `bigint` instant, and the arrays the transition
  // search walks.
  const zone = n % 2 === 0 ? "America/New_York" : "Australia/Lord_Howe";
  const here = instant.toZonedDateTimeISO(zone);
  acc += here.toString().length + here.offset.length;
  acc += here.add({ days: 1, hours: 5 }).until(here, { largestUnit: "hour" }).toString().length;
  acc += here.withTimeZone("Europe/Berlin").startOfDay().hour;
  acc += here.round({ smallestUnit: "hour" }).toPlainDateTime().toString().length;
  acc += here.getTimeZoneTransition("next") === null ? 0 : 1;
  acc += stamp.toZonedDateTime(zone).toPlainDate().day;
}

console.log("acc:", acc);
export {};
