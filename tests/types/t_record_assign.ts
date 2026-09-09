const value: Record<string, string> = { a: 'owned-' + (process.argv[2] ?? 'x'), b: 'second' };
Object.assign(value, value);
console.log(value.a, value.b, Object.keys(value).join(','));
const child: Record<string, { text: string }> = { item: { text: 'alive' } };
Object.assign(child, child);
console.log(child.item!.text);
const first: Record<string, string> = { a: 'first' };
const replacement: Record<string, string> = { a: 'replacement' };
let target = first;
function argument(): Record<string, string> { target = replacement; return { b: 'later' }; }
const assigned = Object.assign(target, argument());
console.log(assigned === first, first.a, first.b, replacement.b);
const incoming: Record<string, string> = { a: 'incoming', c: 'third' };
console.log(Object.assign(first, incoming, first) === first, JSON.stringify(first));
const nums: Record<string, number> = { a: 3, b: NaN };
Object.assign(nums, nums);
console.log(nums.a, nums.b);
const empty: Record<string, string> | null = null;
Object.assign(first, empty);
console.log(first.a);
let effects = '';
function rhs(): Record<string, string> { effects += 'r'; return first; }
try { Object.assign(empty as unknown as Record<string, string>, rhs()); } catch (error) { console.log(error instanceof TypeError, effects); }
export {};
