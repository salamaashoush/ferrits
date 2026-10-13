// A slot of one layout holding a value of a wider one, and an optional
// property written and deleted through the slot. Which properties a value
// has is kept after its fields, so it is at another offset in the wider
// layout, and the write has to find it there rather than in a field.

interface Named { label?: string }
interface Counted extends Named { total: number; zeta: string }

const wide: Counted = { total: 3, zeta: "ZED" };
const slots: Named[] = [wide, { label: "narrow" }];

const first = slots[0]!;
first.label = "set through the slot";
console.log(wide.zeta, wide.total, wide.label, Object.keys(wide), JSON.stringify(first));
console.log("label" in first, Object.hasOwn(wide, "label"));

delete first.label;
console.log(wide.zeta, wide.total, wide.label, Object.keys(wide), JSON.stringify(first));

first.label = "back";
console.log(Object.keys(wide), JSON.stringify(wide));

const second = slots[1]!;
delete second.label;
second.label = "again";
console.log(Object.keys(second), JSON.stringify(slots));
