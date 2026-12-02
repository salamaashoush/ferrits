// Regression test: EventTarget subclasses (native-backed classes) must retain
// and release via their native base counting ops (`ts_target_dup`/`ts_target_drop`)
// even when parallel MIR optimization and parallel LLVM emission run on worker
// threads (>64 bodies).

class Pulse extends EventTarget {
  label: string;
  count: number;
  constructor(label: string) {
    super();
    this.label = label;
    this.count = 0;
  }
  bump(): number {
    this.count += 1;
    return this.count;
  }
}

function f01(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f02(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f03(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f04(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f05(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f06(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f07(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f08(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f09(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f10(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f11(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f12(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f13(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f14(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f15(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f16(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f17(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f18(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f19(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f20(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f21(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f22(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f23(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f24(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f25(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f26(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f27(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f28(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f29(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f30(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f31(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f32(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f33(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f34(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f35(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f36(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f37(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f38(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f39(p: Pulse): number { const fn = () => p.bump(); return fn(); }
function f40(p: Pulse): number { const fn = () => p.bump(); return fn(); }

const p = new Pulse("ok");
let seen = 0;
p.addEventListener("tick", () => { seen += 1; });
p.dispatchEvent(new Event("tick"));

const sum =
  f01(p) + f02(p) + f03(p) + f04(p) + f05(p) + f06(p) + f07(p) + f08(p) +
  f09(p) + f10(p) + f11(p) + f12(p) + f13(p) + f14(p) + f15(p) + f16(p) +
  f17(p) + f18(p) + f19(p) + f20(p) + f21(p) + f22(p) + f23(p) + f24(p) +
  f25(p) + f26(p) + f27(p) + f28(p) + f29(p) + f30(p) + f31(p) + f32(p) +
  f33(p) + f34(p) + f35(p) + f36(p) + f37(p) + f38(p) + f39(p) + f40(p);

p.dispatchEvent(new Event("tick"));
console.log(p.label, p.count, seen, sum);
