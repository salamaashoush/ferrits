class C { n = 1; }
const i: InstanceType<typeof C> = new C();
console.log(i.n);
