// Wave A: ECMAScript standard library parity conformance test.

// 1. Temporal & URLPattern Symbol.toStringTag + ZonedDateTime.compare with strings
console.log("tags:",
  Temporal.Duration.from({ seconds: 1 })[Symbol.toStringTag],
  Temporal.Instant.fromEpochMilliseconds(0)[Symbol.toStringTag],
  new Temporal.PlainDate(2025, 1, 1)[Symbol.toStringTag],
  new Temporal.PlainDateTime(2025, 1, 1)[Symbol.toStringTag],
  new Temporal.PlainMonthDay(1, 1)[Symbol.toStringTag],
  new Temporal.PlainTime(1, 2, 3)[Symbol.toStringTag],
  new Temporal.PlainYearMonth(2025, 1)[Symbol.toStringTag],
  Temporal.ZonedDateTime.from("2025-01-01T00:00:00Z[UTC]")[Symbol.toStringTag],
  new URLPattern({ pathname: "/a" })[Symbol.toStringTag],
);
console.log("zdt compare:",
  Temporal.ZonedDateTime.compare("2025-01-01T00:00:00Z[UTC]", "2025-01-02T00:00:00Z[UTC]"),
  Temporal.ZonedDateTime.compare("2025-01-02T00:00:00Z[UTC]", "2025-01-02T00:00:00Z[UTC]"),
);

// 2. Date Annex B: getYear, setYear, toGMTString
const d1 = new Date(Date.UTC(2025, 5, 15, 12, 0, 0));
console.log("date gmt:", d1.toGMTString());
const d2 = new Date(2025, 5, 15, 12, 0, 0);
console.log("getYear:", d2.getYear());
d2.setYear(99);
console.log("setYear(99):", d2.getFullYear(), d2.getYear());
d2.setYear(2030);
console.log("setYear(2030):", d2.getFullYear(), d2.getYear());
const dinv = new Date(NaN);
console.log("invalid getYear:", Number.isNaN(dinv.getYear()));

// 3. String Annex B HTML wrapper methods (CreateHTML)
console.log("html:",
  "hi".anchor('a"b'),
  "hi".anchor(),
  "hi".link('https://x.test/?a="1"'),
  "hi".fontcolor("red"),
  "hi".fontsize(5),
  "hi".fontsize("large"),
  "x".big(),
  "x".blink(),
  "x".bold(),
  "x".fixed(),
  "x".italics(),
  "x".small(),
  "x".strike(),
  "x".sub(),
  "x".sup(),
);

// 4. BigInt64Array / BigUint64Array statics
console.log("bigint typed:",
  BigInt64Array.BYTES_PER_ELEMENT,
  BigUint64Array.BYTES_PER_ELEMENT,
  BigInt64Array.of(-1n, 0n, 42n).toString(),
  BigUint64Array.from([1n, 2n, 3n]).toString(),
);

// 5. BigInt.prototype.toLocaleString (including > 2^53)
console.log("bigint locale:",
  (1234567n).toLocaleString("en-US"),
  (12345678901234567890123456789n).toLocaleString("en-US"),
  (-9876543210n).toLocaleString("de-DE"),
);

// 6. Array.prototype.toLocaleString & Object.prototype.toLocaleString & Boolean.prototype
console.log("arr locale num:", [1000, 2500.5].toLocaleString("en-US"));
console.log("arr locale big:", [1000n, 2000000n].toLocaleString("en-US"));
console.log("arr locale str:", ["a", "b"].toLocaleString());
console.log("obj locale:", ({ a: 1 }).toLocaleString());
console.log("bool:", true.toString(), false.valueOf());
