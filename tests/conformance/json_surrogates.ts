console.log(JSON.stringify("\uD800"), JSON.stringify("a\uDC00b"), JSON.stringify("😀"));
console.log(JSON.stringify("ÿ￿"), JSON.stringify("\b\f\r"));
const back = JSON.parse('["\\ud800","x\\udfffy","\\ud83d\\ude00"]') as string[];
console.log(back.map((s) => s.length), JSON.stringify(back), back[0] === "\uD800", back[0]!.isWellFormed(), back[2]!.isWellFormed());
console.log(JSON.stringify(String.fromCharCode(0xd800, 0x61, 0xdc00)), String.fromCharCode(0xd83d, 0xde00).length);
