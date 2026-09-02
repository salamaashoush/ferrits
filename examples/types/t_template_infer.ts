// tsllvm-refuses: this type is outside the supported subset
type Head<S> = S extends `${infer H}.${string}` ? H : S;
const h: Head<"a.b"> = "a";
console.log(h);
