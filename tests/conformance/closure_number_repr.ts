function numbers(value: number): void {
  let captured = 0;
  function assign(): void { captured = value / 8; }
  function negativeZero(): number { return -0; }
  function fraction(): number { return 0.125; }
  function negate(input: number): number { return -input; }
  assign();
  console.log(captured, Object.is(captured, -0));
  console.log(negativeZero(), Object.is(negativeZero(), -0));
  console.log(fraction(), negate(value), Object.is(negate(value), -0));
}

for (const value of [0, -0, 1, -1, 1.5, -1.5, Number.MIN_VALUE,
  -Number.MIN_VALUE, Infinity, -Infinity, NaN]) numbers(value);
