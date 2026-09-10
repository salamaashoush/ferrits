console.log(globalThis.Number.isNaN(NaN), globalThis.Number.isFinite(Infinity));
console.log(globalThis.Math.max(1.25, 2.5), globalThis.Math.PI === Math.PI);
console.log(globalThis.JSON.stringify({ value: 42 }));

function localNumber(): void {
  const Number = { isNaN: (_value: number): boolean => false };
  console.log(Number.isNaN(NaN), globalThis.Number.isNaN(NaN));
}
localNumber();

function localGlobal(): void {
  const globalThis = { Number: { isNaN: (_value: number): string => "local" } };
  console.log(globalThis.Number.isNaN(NaN));
}
localGlobal();
