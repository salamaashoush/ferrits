'use strict';

var has = Object.prototype.hasOwnProperty;

function Store() {}
if (Object.create) {
  Store.prototype = Object.create(null);
}

function Entry(key, value) {
  this.key = key;
  this.value = value;
}

function Counter(initial) {
  this.total = initial || 0;
  this.entries = new Store();
}

Counter.prototype.add = function add(key, delta) {
  var item = new Entry(key, delta);
  this.entries[key] = item.value;
  this.total += delta;
  return this;
};

Counter.prototype.hasKey = function hasKey(key) {
  return has.call(this.entries, key);
};

Counter.prototype.getTotal = function getTotal() {
  return this.total;
};

Counter.prototype.inc = Counter.prototype.add;
Counter.defaultStep = 5;
Counter.Counter = Counter;

if ('undefined' !== typeof module) {
  module.exports = Counter;
}
