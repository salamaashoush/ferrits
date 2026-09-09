function classify(value: unknown): void {
  console.log(value instanceof Error, value instanceof TypeError,
    value instanceof RangeError, value instanceof SyntaxError,
    (value as Error).name);
}
function absent(): (() => void) | undefined { return undefined; }
try { console.log((absent() as any).missing); } catch (error) {
  classify(error);
  (error as Error).name = 'RangeError';
  classify(error);
}
try { JSON.parse('{'); } catch (error) { classify(error); }
try { 'x'.repeat(-1); } catch (error) { classify(error); }
function erase(error: Error): unknown { return error; }
function raise(error: Error): void { throw error; }
const type = new TypeError('typed');
classify(erase(type));
try { raise(type); } catch (error) { classify(error); }
async function rejected(): Promise<void> {
  try { await fetch('http://['); } catch (error) { classify(error); }
}
rejected();
