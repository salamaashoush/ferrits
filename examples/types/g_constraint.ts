function len<T extends { length: number }>(x: T): number { return x.length; }
console.log(len("abc"), len([1, 2]));
