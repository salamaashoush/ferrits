// A tag that is not a Unicode locale identifier stops every Intl entry point
// with the RangeError V8 throws: `_` is not a separator, a private-use tag
// has no language, and an extension, a duplicate variant or a duplicate
// singleton is refused after the base, which V8 names lowercased where a
// malformed base is named as written. `Intl.Locale` says it its own way.
const tags = ["en", "en-US", "x-private", "en_US", "en-a-b", "en-x-a", "i-klingon", "zz", "art-lojban", "de-1996-1996", "en-u-ca-gregory", "en-u", "en-u-ca-gregory-u-nu-latn", "en-GB-oed", "de-DE-", "abcd", "abcdefghi", "en-Latn-US-valencia", "en-t-zh", "en-x", "1234", "en-US-u-co-phonebk-x-foo-bar", "sr-Latn-RS", "zh-Hant-TW", "und", "en-0001", "en-12345"];
for (const t of tags) {
  const out: string[] = [t];
  try { out.push(JSON.stringify(Intl.getCanonicalLocales(t))); } catch (e) { out.push((e as Error).name + ":" + (e as Error).message); }
  try { out.push(String("a".localeCompare("b", t))); } catch (e) { out.push((e as Error).name + ":" + (e as Error).message); }
  try { out.push(new Intl.Collator(t).resolvedOptions().locale); } catch (e) { out.push((e as Error).name + ":" + (e as Error).message); }
  try { out.push(new Intl.Locale(t).baseName); } catch (e) { out.push((e as Error).name + ":" + (e as Error).message); }
  console.log(out.join(" | "));
}
for (const t of ["de-DE-","en-GB-oed","en_US","EN-a-B","EN-x","X-Private","En-US-u","ABCD","En-12345-12345","I-KLINGON","En--US","ZH-MIN","Cel-Gaulish","en-GB-OED","SGN-BE-FR","EN-1996-1996","en-u-ca-gregory-U-nu-latn","Abcdefghi","en-Latn-Latn","EN-T"]) {
  try { Intl.getCanonicalLocales(t); console.log(t, "ok"); } catch (e) { console.log(t, "->", (e as Error).message); }
}
export {};
