class Columns {
  signed = new BigInt64Array(4);
  unsigned = new BigUint64Array(4);
  copy(from: number, to: number): bigint {
    const value = this.signed[from]!;
    this.unsigned[to] = value;
    return this.signed[to] = value;
  }
}
const columns = new Columns();
columns.signed[0] = -9007199254740993n;
columns.signed[1] = 9223372036854775807n;
console.log(columns.copy(0, 2), columns.copy(1, 3));
console.log(columns.signed.join(","), columns.unsigned.join(","));
let calls = 0;
function value(): bigint { calls++; return 18446744073709551617n; }
console.log(columns.signed[9] = value(), calls, columns.signed.length);
console.log(columns.unsigned[0] = value(), columns.unsigned[0], calls);
