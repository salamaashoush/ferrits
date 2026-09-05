type Status = 200 | 204 | 301 | 404;
type Contentless = 204 | 301;
type Contentful = Exclude<Status, Contentless>;
type Only = Extract<Status, Contentless>;
const a: Contentful = 404;
const b: Only = 301;
console.log(a, b);
