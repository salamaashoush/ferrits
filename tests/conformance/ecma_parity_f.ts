// Wave F: ECMAScript Standard Parity
// - Intl.Locale.prototype.{getCalendars, getCollations, getHourCycles, getNumberingSystems, getTimeZones, getTextInfo, getWeekInfo}
// - ES2022 RegExp `d` flag (`hasIndices` + `match.indices` for literals, dynamic RegExp, Unicode/libregexp, optional groups, UTF-16 surrogates, matchAll)

const tags = [
  "en",
  "en-US",
  "en-GB",
  "ar-EG",
  "ar-SA",
  "he-IL",
  "fa-IR",
  "zh-Hans-CN",
  "ja-JP",
  "fr-FR",
  "en-IN",
  "de-DE-u-ca-buddhist-co-phonebk-hc-h24-nu-arab",
  "en-US-u-fw-mon",
  "en-US-u-fw-wed",
  "en-US-u-fw-sun",
  "en-u-rg-gbzzzz",
  "und",
];

for (const tag of tags) {
  const l = new Intl.Locale(tag);
  const tz = l.getTimeZones();
  const ti = l.getTextInfo();
  const wi = l.getWeekInfo();
  console.log(
    tag,
    JSON.stringify({
      cal: l.getCalendars(),
      col: l.getCollations(),
      hc: l.getHourCycles(),
      nu: l.getNumberingSystems(),
      tzLen: tz ? tz.length : -1,
      tzFirst: tz && tz.length > 0 ? tz[0] : "",
      dir: ti.direction,
      fd: wi.firstDay,
      wk: wi.weekend,
    }),
  );
}

// ES2022 RegExp `d` flag (hasIndices)
const lit = /a(b)(c)?/d;
console.log("lit flags:", lit.flags, "hasIndices:", lit.hasIndices);
const m1 = lit.exec("xxabyy");
console.log("m1:", m1?.[0], m1?.[1], m1?.[2], JSON.stringify(m1?.indices));

const m2 = /b/d.exec("ab");
console.log("m2:", m2?.indices?.[0]?.[0], m2?.indices?.[0]?.[1]);

const noD = /b/.exec("ab");
console.log("noD indices:", noD?.indices);

// Non-BMP UTF-16 code-unit indices
const emojiM = /(😀)(a)/d.exec("x😀a");
console.log("emoji:", JSON.stringify(emojiM?.indices));

// matchAll with d + g
const allIdx: number[][] = [];
for (const m of "ab12cd34".matchAll(/(\d+)/dg)) {
  const pair = m.indices?.[1];
  if (pair) allIdx.push(pair);
}
console.log("matchAll:", JSON.stringify(allIdx));

// Dynamic RegExp (tree engine + libregexp Unicode engine)
const dyn = new RegExp("([a-z]+)(\\d+)?", "gid");
console.log("dyn flags:", dyn.flags, "hasIndices:", dyn.hasIndices);
const dm1 = dyn.exec("foo12 bar");
const dm2 = dyn.exec("foo12 bar");
console.log("dm1:", JSON.stringify(dm1?.indices), "dm2:", JSON.stringify(dm2?.indices));

const uni = new RegExp("\\p{L}+", "du");
console.log("uni flags:", uni.flags, "hasIndices:", uni.hasIndices);
const um = uni.exec("123abc456");
console.log("um:", um?.[0], JSON.stringify(um?.indices));
