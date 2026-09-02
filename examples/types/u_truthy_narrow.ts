function len(v: string | undefined): number { return v ? v.length : 0; }
console.log(len("abc"), len(undefined));
