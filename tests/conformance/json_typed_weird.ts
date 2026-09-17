function src(s: string): string { return s.trim(); }
interface W { "käse": number; "a b": string; "esc\"aped": boolean; dup: number; __proto__x: number }
const w = JSON.parse(src('{"k\\u00e4se":1,"a b":"s","esc\\"aped":true,"dup":1,"dup":2,"__proto__x":3,"__proto__":{"x":1}}')) as W;
console.log(w["käse"], w["a b"], w["esc\"aped"], w.dup, w.__proto__x);
const nums = JSON.parse(src("[0,-0,1e3,1E-2,123456789012345678901234567890,0.1,2.5e-324,1.7976931348623157e308,1e309,-1e309]")) as number[];
console.log(nums, Object.is(nums[1], -0));
const strs = JSON.parse(src('["","\\u0000","\\ud800","\\ud83d\\ude00","tab\\there","/\\/","\\b\\f\\n\\r"]')) as string[];
console.log(strs.map((s) => s.length), JSON.stringify(strs));
