// `node:stream/web` overlay: adds ByteLengthQueuingStrategy, CountQueuingStrategy,
// and ReadableStreamTee beside the built-in Web Streams classes.

export { ByteLengthQueuingStrategy, CountQueuingStrategy } from "../../global/web_parity.ts";

export function ReadableStreamTee<T>(
  stream: ReadableStream<T>,
  _cloneForBranch2?: boolean,
): [ReadableStream<T>, ReadableStream<T>] {
  return stream.tee();
}
