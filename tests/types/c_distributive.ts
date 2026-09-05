type NoNull<T> = T extends null | undefined ? never : T;
const a: NoNull<string | null> = "s";
console.log(a);
