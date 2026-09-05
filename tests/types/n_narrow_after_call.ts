function get(): string | undefined { return "x"; }
const v = get();
if (v !== undefined) console.log(v.length);
else console.log(-1);
