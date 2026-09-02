function describe(this: { n: number }): string { return `n=${this.n}`; }
const o = { n: 5, describe };
console.log(o.describe());
