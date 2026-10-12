type Step<T> = (value: T) => Chain<T>;

type Chain<T, Tag = string> = {
  before?: Chain<T, Tag>;
  tag: Tag;
  total: T;
  add: Step<T>;
  twice: Step<T>;
} & { label: string };

function chain(total: number): Chain<number> {
  return {
    tag: "sum",
    total,
    label: `at ${total}`,
    add: (value: number): Chain<number> => chain(total + value),
    twice: (value: number): Chain<number> => chain(total + value * 2),
  };
}

const first = chain(1);
const second = first.add(2);
second.before = first;
const third = second.twice(3);
third.before = second;
const last = third.add(4);
last.before = third;

console.log(last.total, last.label, last.tag);
console.log(last.before?.total, last.before?.before?.label, last.before?.before?.before?.total);
console.log(last.before?.before?.before?.before === undefined);
