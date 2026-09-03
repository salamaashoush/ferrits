// No annotations at all, which is what a published `dist` looks like: `this`
// is the receiver the declaration named and the parameter types come from
// there too.
Array.prototype.first = function () {
  return this[0];
};

globalThis.shimLoaded = true;

export const version = "1.0.0";
