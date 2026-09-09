for (const count of [-Infinity, -1, -0.5, 0, 0.5, 1, 2.9, 3, 17, NaN, Infinity]) {
  for (const text of ['', 'x', '😀!']) {
    try { console.log(text.repeat(count)); }
    catch (error) { console.log(error instanceof RangeError, (error as Error).name); }
  }
}
console.log(''.repeat(1e100));
