// bun-diverges: bun writes a plain space where node writes U+2009 THIN SPACE
// in front of `zh-TW`'s flexible day period. Both engines bundle ICU4C and
// this is a difference in which of them applies the spacing, not in what
// either formats. node is the reference the contract names, so what is
// compared exactly is node.
//
// `Intl.DateTimeFormat`, which has two ways in and the standard makes them
// exclusive. `dateStyle` and `timeStyle` are CLDR's length patterns read
// whole, which `udat_open` takes as two lengths; the field options become a
// *skeleton* while compiling, exactly as the number options become one, and
// `udatpg_getBestPattern` turns that into the locale's own pattern.
//
// Every timestamp here is formatted in a written zone. A format with no
// `timeZone` is the host's, which is not something a test can compare.
//
// Four things here were found by sweeping against node and none of them
// follows from reading ICU's documentation.
//
// **The narrow no-break space does not reach the answer.** CLDR 42 put U+202F
// in front of `AM`, and node writes U+0020 there. It is a date-time behaviour
// rather than a general one: both engines keep U+202F in the group separators
// `Intl.NumberFormat` produces for French.
//
// **`hour12` is not a fixed cycle.** Which twelve-hour form it means is the
// locale's, and not its *default* cycle either: `de-DE` and `ja-JP` both
// default to h23, and `hour12: true` is h12 in the first and h11 in the
// second, so midnight is `12:00` there and `0:00` here.
//
// **The hour has to come before the day period in a skeleton.** `jBBBB` is an
// hour beside a flexible day period and `BBBBj` is an hour with `a` after it
// and the day period thrown away.
//
// **A style whose cycle changes is rebuilt through its skeleton**, not handed
// to a locale carrying the cycle as a keyword. That answers with the other
// locale's length pattern, which disagrees about the hour's width in both
// directions and loses what else the style carried: `zh-TW` writes a flexible
// day period and the keyworded open replaced it with am and pm.

const stamp = new Date(Date.UTC(2026, 8, 4, 13, 45, 7, 250));
const midnight = new Date(Date.UTC(2026, 8, 4, 0, 30, 0));

// The two lengths, which are CLDR's own patterns.
for (const locale of ["en-US", "en-GB", "de-DE", "ja-JP", "ar-EG"]) {
  const full = new Intl.DateTimeFormat(locale, { dateStyle: "full", timeZone: "UTC" });
  const both = new Intl.DateTimeFormat(locale, {
    dateStyle: "medium",
    timeStyle: "short",
    timeZone: "UTC",
  });
  console.log(locale, "|", full.format(stamp), "|", both.format(stamp));
}

// The field options, which are the skeleton.
const long = new Intl.DateTimeFormat("en-GB", {
  year: "numeric",
  month: "long",
  day: "numeric",
  timeZone: "UTC",
});
console.log(long.format(stamp));
const weekday = new Intl.DateTimeFormat("ja-JP", {
  weekday: "long",
  year: "numeric",
  month: "short",
  day: "numeric",
  timeZone: "UTC",
});
console.log(weekday.format(stamp));
const padded = new Intl.DateTimeFormat("en-US", {
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  timeZone: "UTC",
});
console.log(padded.format(stamp));
const fractional = new Intl.DateTimeFormat("en-US", {
  minute: "2-digit",
  second: "2-digit",
  fractionalSecondDigits: 3,
  timeZone: "UTC",
});
console.log(fractional.format(stamp));
const era = new Intl.DateTimeFormat("en-US", {
  era: "long",
  year: "numeric",
  timeZone: "UTC",
});
console.log(era.format(stamp));

// The hour, which is the part with the rules in it. `ja-JP` is the locale
// whose twelve-hour form starts at zero.
for (const locale of ["en-US", "de-DE", "ja-JP", "ko-KR"]) {
  const own = new Intl.DateTimeFormat(locale, {
    hour: "numeric",
    minute: "2-digit",
    timeZone: "UTC",
  });
  const twelve = new Intl.DateTimeFormat(locale, {
    hour: "numeric",
    minute: "2-digit",
    hour12: true,
    timeZone: "UTC",
  });
  const twenty4 = new Intl.DateTimeFormat(locale, {
    hour: "numeric",
    minute: "2-digit",
    hour12: false,
    timeZone: "UTC",
  });
  console.log(
    locale,
    "|",
    own.format(midnight),
    "|",
    twelve.format(midnight),
    "|",
    twenty4.format(midnight),
  );
}

// Each cycle written out, where `h11` and `h24` are the two the pattern
// generator normalises away unless the locale carries them.
for (const locale of ["en-US", "en-GB"]) {
  const eleven = new Intl.DateTimeFormat(locale, {
    hour: "numeric",
    minute: "2-digit",
    hourCycle: "h11",
    timeZone: "UTC",
  });
  const twentyFour = new Intl.DateTimeFormat(locale, {
    hour: "numeric",
    minute: "2-digit",
    hourCycle: "h24",
    timeZone: "UTC",
  });
  console.log(locale, "|", eleven.format(midnight), "|", twentyFour.format(midnight));
}

// A style whose cycle the call changed, which is the rebuild through the
// skeleton. `zh-TW` is the one that keeps its flexible day period.
for (const locale of ["en-US", "en-GB", "ko-KR", "zh-TW"]) {
  const styled = new Intl.DateTimeFormat(locale, {
    dateStyle: "short",
    timeStyle: "medium",
    hour12: true,
    timeZone: "UTC",
  });
  console.log(locale, "|", styled.format(midnight));
}

// The flexible day period asked for by name, which is a word rather than a
// marker in every locale that has one.
const period = new Intl.DateTimeFormat("en-US", {
  dayPeriod: "long",
  hour: "numeric",
  timeZone: "UTC",
});
console.log(period.format(midnight), "|", period.format(stamp));

// The zone, which is the one thing here a program may read out of a request
// and which is therefore checked at run time rather than while compiling.
const berlin = new Intl.DateTimeFormat("en-US", {
  timeStyle: "long",
  timeZone: "Europe/Berlin",
});
const tokyo = new Intl.DateTimeFormat("en-US", {
  dateStyle: "medium",
  timeStyle: "short",
  timeZone: "Asia/Tokyo",
});
console.log(berlin.format(stamp), "|", tokyo.format(stamp));
const named = new Intl.DateTimeFormat("en-US", {
  year: "numeric",
  month: "numeric",
  day: "numeric",
  timeZoneName: "short",
  timeZone: "UTC",
});
console.log(named.format(stamp));

// The milliseconds a `Date` holds, which node's own signature takes beside it.
console.log(long.format(1788508800000));

console.log(Intl.DateTimeFormat.supportedLocalesOf(["de-DE", "nb", "zz"]).join(","));
