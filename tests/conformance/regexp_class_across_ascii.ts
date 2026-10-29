// A character class whose range starts in ASCII and ends past it is tested
// on both halves: node's `INVALID_PATH_REGEX`, `/[^!-ÿ]/`, is false
// for every printable ASCII character and true for a space and for what is
// past latin1.
const unescaped = /[^!-ÿ]/;
console.log(unescaped.test("/p?q=1"), unescaped.test("a b"), unescaped.test("é"), unescaped.test("Ā"));
const latin = /[A-é]+/;
console.log(latin.exec("..AZaz~é€")?.[0]);
const upper = /[A-Z]/;
console.log(upper.test("Q"), upper.test("q"));
export {};
