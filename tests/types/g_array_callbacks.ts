const xs = [1, 2, 3];
console.log(xs.map(n => n * 2).join(","), xs.filter(n => n > 1).length, xs.reduce((a, b) => a + b, 0));
