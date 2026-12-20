// ferrits-refuses: intrinsic function properties require their property descriptors
function key(value: number) { return value; }
console.log((key as any).length);
