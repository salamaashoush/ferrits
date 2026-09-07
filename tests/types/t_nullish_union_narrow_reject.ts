// tsc-rejects: TS2322
function invalid(value: null | undefined): void {
  const optionalNumber: number | undefined = value;
  console.log(optionalNumber);
}
invalid(null);
export {};
