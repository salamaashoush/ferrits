import { strictEqual } from "node:assert";

const record: Record<string, number> = {};
record["p1"] = 1;
record["p2"] = 2;
record["p3"] = 3;
record["p4"] = 4;
record["2"] = 20;
record["0"] = 0;
record["1"] = 10;
delete record["p1"];
delete record["p3"];
record["p1"] = 5;
strictEqual(Object.keys(record).join(","), "0,1,2,p2,p4,p1");
strictEqual(Object.values(record).join(","), "0,10,20,2,4,5");
strictEqual(JSON.stringify(Object.entries(record)), '[["0",0],["1",10],["2",20],["p2",2],["p4",4],["p1",5]]');
strictEqual(Object.getOwnPropertyNames(record).join(","), "0,1,2,p2,p4,p1");
strictEqual(Reflect.ownKeys(record).join(","), "0,1,2,p2,p4,p1");
let walked = "";
for (const key in record) walked += key + ",";
strictEqual(walked, "0,1,2,p2,p4,p1,");

const boundary: Record<string, string> = {};
for (const key of ["4294967295", "z", "4294967294", "9007199254740991", "2", "01", "-0", "0", "1.0", ""]) {
  boundary[key] = key;
}
const expected = "0,2,4294967294,4294967295,z,9007199254740991,01,-0,1.0,";
strictEqual(Object.keys(boundary).join(","), expected);
strictEqual(Object.values(boundary).join(","), expected);
const fixed = { "4294967295": 1, z: 2, "4294967294": 3, "9007199254740991": 4, "2": 5 };
strictEqual(Object.keys(fixed).join(","), "2,4294967294,4294967295,z,9007199254740991");
strictEqual(JSON.stringify(fixed), '{"2":5,"4294967294":3,"4294967295":1,"z":2,"9007199254740991":4}');

const text = '{"z":0,"10":10,"2":2,"nested":{"b":1,"3":3,"1":1},"4294967295":5}';
strictEqual(JSON.stringify(JSON.parse(text)), '{"2":2,"10":10,"z":0,"nested":{"1":1,"3":3,"b":1},"4294967295":5}');
strictEqual(JSON.stringify(record), '{"0":0,"1":10,"2":20,"p2":2,"p4":4,"p1":5}');
console.log(record);
console.log(JSON.parse(text));

const map = new Map<string, number>();
map.set("z", 0);
map.set("10", 10);
map.set("2", 2);
strictEqual([...map.keys()].join(","), "z,10,2");
const copied = Object.fromEntries(map);
strictEqual(Object.keys(copied).join(","), "2,10,z");
strictEqual([...map.keys()].join(","), "z,10,2");
strictEqual(Object.keys({}).length, 0);

function retainedValues(): string[] {
  const values: Record<string, string> = {};
  values["label"] = "last";
  values["7"] = "seven";
  values["3"] = "three";
  return Object.values(values);
}
strictEqual(retainedValues().join(","), "three,seven,last");

const flags: Record<string, boolean> = {};
flags["last"] = true;
flags["9"] = false;
flags["1"] = true;
strictEqual(JSON.stringify(Object.entries(flags)), '[["1",true],["9",false],["last",true]]');

const large: Record<string, number> = {};
large["first"] = -1;
for (let i = 63; i >= 0; i--) large[String(i)] = i;
for (let i = 0; i < 64; i += 2) delete large[String(i)];
large["last"] = -2;
large["0"] = 0;
const names = Object.keys(large);
strictEqual(names.length, 35);
strictEqual(names[0], "0");
for (let i = 0; i < 32; i++) strictEqual(names[i + 1], String(i * 2 + 1));
strictEqual(names[33], "first");
strictEqual(names[34], "last");

const changing: Record<string, number> = {};
changing["a"] = 1;
changing["b"] = 2;
strictEqual(Object.keys(changing).join(","), "a,b");
changing["0"] = 0;
strictEqual(Object.keys(changing).join(","), "0,a,b");
delete changing["0"];
strictEqual(Object.keys(changing).join(","), "a,b");
for (let i = 0; i < 32; i++) {
  changing[String(i)] = i;
  strictEqual(Object.keys(changing)[0], String(i));
  delete changing[String(i)];
  strictEqual(Object.keys(changing).join(","), "a,b");
}

const compacted: Record<string, number> = {};
for (let i = 0; i < 128; i++) compacted["old" + i] = i;
strictEqual(Object.keys(compacted).length, 128);
for (let i = 2; i < 128; i++) delete compacted["old" + i];
for (let i = 2; i < 127; i++) compacted["new" + i] = i;
compacted["0"] = 0;
strictEqual(Object.keys(compacted).length, 128);
strictEqual(Object.keys(compacted)[0], "0");

console.log("property order passed");
