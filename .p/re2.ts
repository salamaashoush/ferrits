const r = /a/g;
console.log(r.lastIndex);
r.lastIndex = 0;
console.log(r.test("a"));
