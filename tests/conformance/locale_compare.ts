// `localeCompare` collates the way `Intl.Collator` does, with the locales and
// options a call writes, rather than comparing code points.
console.log("a".localeCompare("B"), "B".localeCompare("a"), "a".localeCompare("a"));
console.log("résumé".localeCompare("resume"), "resume".localeCompare("résumé"));
console.log("a".localeCompare("A", "en", { sensitivity: "base" }));
console.log("a".localeCompare("á", "en", { sensitivity: "accent" }));
console.log("item10".localeCompare("item9", undefined, { numeric: true }));
console.log("item10".localeCompare("item9"));
console.log("ä".localeCompare("z", "de"), "ä".localeCompare("z", "sv"));

const words = ["zebra", "Apple", "éclair", "apple", "Zulu", "banana", "item10", "item2"];
console.log([...words].sort((a, b) => a.localeCompare(b)).join(","));
console.log([...words].sort((a, b) => a.localeCompare(b, "en", { caseFirst: "upper" })).join(","));
console.log([...words].sort((a, b) => a.localeCompare(b, undefined, { numeric: true })).join(","));

function tag(): string {
  return process.argv.length > 100 ? "de" : "sv";
}
const locale = tag();
console.log(["ä", "z", "a", "ö"].sort((a, b) => a.localeCompare(b, locale)).join(","));
console.log(["ä", "z", "a", "ö"].sort((a, b) => a.localeCompare(b, "de")).join(","));
