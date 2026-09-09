for (const value of [NaN, Infinity, -Infinity, -0, 1.9, -1.9, 4294967297,
  -4294967297, 9223372036854778000, -9223372036854778000, 1e100]) {
  console.log(~value, value | 2, value & 3, value ^ 7,
    value << 1, value >> 1, value >>> 1, 8 << value);
  let compound = value;
  console.log(compound |= 2, compound ^= 7, compound >>>= 1);
}
