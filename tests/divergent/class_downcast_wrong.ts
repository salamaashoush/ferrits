// irreconcilable: a field read through the wrong layout is a wrong load.
// A downcast to a class the value is not stops where it is written. node
// reads the missing field as `undefined` and goes on; here the pointer would
// be read at another class's offsets, so the assertion is checked and throws
// the `TypeError` `ts_unknown_cast` names.
class Ping extends Event {
  count = 3;
}

const events: Event[] = [new Event("plain")];
try {
  console.log((events[0] as Ping).count);
} catch (e) {
  console.log("threw", e instanceof TypeError);
}
