function inspect(view: ArrayBufferView): void {
  const value: unknown = view;
  console.log(ArrayBuffer.isView(view), ArrayBuffer.isView(value));
  if (ArrayBuffer.isView(value)) {
    console.log(value.byteLength, value.buffer.byteLength);
  }
}
inspect(new DataView(new ArrayBuffer(8), 2, 4));
