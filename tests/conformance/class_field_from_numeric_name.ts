// A field with no annotation, initialised from a name bound to a number.
//
// The name is a key as well, `[MAX]: true` being a property spelled "64",
// and the field reading it is still a number: it is incremented, compared and
// written a number again.
const MAX = 64;
let start = 0;
const label = "lane";

class Lane {
  limit = MAX;
  at = start;
  name = label;
  [MAX] = true;
  bump(n: number): number {
    this.at += n;
    return this.at < this.limit ? this.at : this.limit;
  }
}

start = 5;
const lane = new Lane();
console.log(lane.bump(10), lane.bump(100), lane.limit + 1, lane.name.length, lane[64]);
console.log(new Lane().at);
