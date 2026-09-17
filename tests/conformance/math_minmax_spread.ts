const xs = [3, 9, 2], ys: number[] = [], fr = [0.5, -1.5];
console.log(Math.max(0, ...xs), Math.min(100, ...xs, 1), Math.max(...ys), Math.max(-5, ...ys), Math.min(...xs, ...fr), Math.max(1, ...fr, NaN), Math.max(...xs));
