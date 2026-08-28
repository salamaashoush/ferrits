// Creating timers, which is what a server holding a timeout per connection
// does once per connection.
//
// The pending set was a sorted list, so each creation walked it and the whole
// loop was quadratic: at twenty thousand that is two hundred million
// comparisons before a single one has fired. A heap makes each creation
// logarithmic, and this is the shape that says so.
const N = 20000;
const start = Date.now();
let fired = 0;
for (let i = 0; i < N; i++) {
  setTimeout(() => { fired = fired + 1; }, (i % 50) + 1);
}
console.log("timers:" + (Date.now() - start));
setTimeout(() => { console.log("check:" + fired); }, 300);
