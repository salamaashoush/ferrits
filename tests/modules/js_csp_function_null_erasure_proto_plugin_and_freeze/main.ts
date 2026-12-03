import {
  optionalGlobalHook,
  freezeAndDefine,
  nullableHolderLifecycle,
  callLiteralWidening,
  mutableNullLocal,
  attachProtoPlugin,
} from "./lib.mjs";

console.log("hook", optionalGlobalHook());
const fd = freezeAndDefine();
console.log("freeze", fd.frozen.join(","), fd.defined, fd.props);
console.log("holder", nullableHolderLifecycle());
console.log("widen", callLiteralWidening("b", 2, true));
console.log("null-local", mutableNullLocal(["a", "foo", "bar"]));
class Dummy {
  value = 1;
}
console.log("proto", attachProtoPlugin(Dummy));
