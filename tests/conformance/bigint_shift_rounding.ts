for (let width = 32; width <= 512; width += 32) {
  const top = 1n << BigInt(width);
  for (const value of [top - 1n, top, top + 1n, top * top - top + 1n]) {
    for (let bits = 0; bits <= width * 2 + 1; bits++) {
      const shift = BigInt(bits);
      console.log(`${value} ${bits} ${value >> shift} ${-value >> shift} ${-value << -shift}`);
    }
  }
}
