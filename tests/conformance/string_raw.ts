// `String.raw`: each piece as written, escapes and all, with the values
// between them, which is how a regular expression is assembled out of parts.

const NUM = String.raw`0|[1-9]\d*`;
const ID = String.raw`(?:${NUM}|\d*[a-zA-Z-][\da-zA-Z-]*)`;
console.log(NUM, ID, String.raw`a\nb${1 + 1}\t${"c"}`.length);
const VERSION = new RegExp(String.raw`^(${NUM})\.(${NUM})$`);
console.log(VERSION.test("1.20"), VERSION.test("01.2"));
