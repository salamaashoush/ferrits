// Classes of a program's own over `Event` and `EventTarget`.
//
// The value is the runtime's own event or target, so it goes wherever one of
// those goes and the base's members answer on it; what the class adds lives
// beside it. A listener handed an `Event` narrows back to the class with
// `instanceof`, which is how the Web platform's own subclasses are read.

class PingEvent extends Event {
  count: number;
  label = "ping";

  constructor(count: number, cancelable: boolean) {
    super("ping", { cancelable });
    this.count = count;
  }

  describe(): string {
    return this.label + " " + this.type + ":" + this.count;
  }
}

// A second level, overriding a method the first declared.
class LoudPingEvent extends PingEvent {
  constructor(count: number) {
    super(count * 10, false);
    this.label = "LOUD";
  }

  describe(): string {
    return super.describe().toUpperCase();
  }
}

class Counter extends EventTarget {
  total = 0;
  seen: string[] = [];

  bump(n: number): boolean {
    this.total += n;
    return this.dispatchEvent(new PingEvent(this.total, true));
  }

  shout(n: number): void {
    this.dispatchEvent(new LoudPingEvent(n));
  }
}

const counter = new Counter();
counter.addEventListener("ping", (e) => {
  if (e instanceof LoudPingEvent) {
    counter.seen.push("loud " + e.describe());
  } else if (e instanceof PingEvent) {
    counter.seen.push(e.describe() + " cancelable=" + e.cancelable);
    if (e.count > 4) e.preventDefault();
  } else {
    counter.seen.push("plain " + e.type);
  }
});

console.log(counter.bump(2));
console.log(counter.bump(3));
counter.shout(7);
counter.dispatchEvent(new Event("ping"));
for (const line of counter.seen) console.log(line);
console.log(counter.total);

// What each value is, asked of the base and of the class.
const ping = new PingEvent(1, false);
const plain = new Event("ping");
console.log(ping instanceof Event, ping instanceof PingEvent, ping instanceof LoudPingEvent);
console.log(plain instanceof PingEvent, counter instanceof EventTarget);

// A value of the class where the base is asked for, and back.
function typeOf(e: Event): string {
  return e.type;
}
console.log(typeOf(ping), ping.defaultPrevented);

// A target whose listener holds the target, which is the cycle every
// emitter makes.
class Relay extends EventTarget {
  hops = 0;
  constructor() {
    super();
    this.addEventListener("hop", () => {
      this.hops++;
    });
  }
}
const relay = new Relay();
relay.dispatchEvent(new Event("hop"));
relay.dispatchEvent(new Event("hop"));
console.log("hops", relay.hops);

// No constructor anywhere in the chain: the class takes what `new Event`
// takes, and a field initialiser still runs.
class Plain extends Event {
  seen = 1;
}
const plainClass = new Plain("plain", { bubbles: true });
console.log(plainClass.type, plainClass.bubbles, plainClass.seen, plainClass instanceof Plain);

// A member of the value reached through `super`, which is the value's own.
class Quiet extends EventTarget {
  heard = 0;
  listen(): void {
    super.addEventListener("quiet", () => {
      this.heard++;
    });
  }
}
const quiet = new Quiet();
quiet.listen();
quiet.dispatchEvent(new Event("quiet"));
console.log("heard", quiet.heard);
