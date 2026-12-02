var V = (function () {
  function v(x, y) {
    this.x = x;
    this.y = y;
  }
  return (
    (v.prototype.sum = function () {
      return this.x + this.y;
    }),
    (v.prototype.scale = function (k) {
      return new V(this.x * k, this.y * k);
    }),
    v
  );
})();

export { V as Vec2 };
