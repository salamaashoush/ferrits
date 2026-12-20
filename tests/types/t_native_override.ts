// ferrits-refuses: `Loud.dispatchEvent` redeclares `EventTarget.dispatchEvent`
// A class over `EventTarget` overriding one of its members. A call through a
// value typed `EventTarget` goes to the runtime's own and never reaches this
// one, where JavaScript dispatches to it, so the declaration is refused by
// name rather than obeyed on some calls and not others.
class Loud extends EventTarget {
  count = 0;
  dispatchEvent(e: Event): boolean {
    this.count++;
    return super.dispatchEvent(e);
  }
}
const loud: EventTarget = new Loud();
loud.dispatchEvent(new Event("x"));
