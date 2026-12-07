// 1. WebSocket readyState constants
console.log("ws:", WebSocket.CONNECTING, WebSocket.OPEN, WebSocket.CLOSING, WebSocket.CLOSED);

// 2. Event static phase constants & legacy prototype members
console.log("ev phases:", Event.NONE, Event.CAPTURING_PHASE, Event.AT_TARGET, Event.BUBBLING_PHASE);
const ev = new Event("tick", { cancelable: true });
console.log("ev init:", ev.type, ev.cancelBubble, ev.returnValue, ev.srcElement);
ev.returnValue = false;
ev.cancelBubble = true;
console.log("ev after:", ev.defaultPrevented, ev.returnValue, ev.cancelBubble);
ev.initEvent("renamed", true, false);
console.log("ev reinit:", ev.type, ev.bubbles, ev.cancelable);

// 3. URL.createObjectURL / revokeObjectURL
const blob = new Blob(["hello world"], { type: "text/plain" });
const objUrl = URL.createObjectURL(blob);
console.log("blob url:", objUrl.startsWith("blob:"), objUrl.length > 10);
URL.revokeObjectURL(objUrl);

// 4. URLPattern
const p1 = new URLPattern({ pathname: "/users/:id/posts/:postId(\\d+)" });
console.log("p1 regex:", p1.hasRegExpGroups, p1.pathname);
console.log(
  "p1 test:",
  p1.test("https://example.com/users/alice/posts/42"),
  p1.test("https://example.com/users/alice/posts/abc"),
);
const m1 = p1.exec("https://example.com/users/alice/posts/42");
console.log("p1 exec:", m1?.pathname.groups["id"], m1?.pathname.groups["postId"]);

const p2 = new URLPattern("/api/*", "https://game.example.com");
console.log("p2:", p2.hostname, p2.test("https://game.example.com/api/v1/match"), p2.test("https://other.com/api/v1"));

// 5. BroadcastChannel
const bc1 = new BroadcastChannel("game-lobby");
const bc2 = new BroadcastChannel("game-lobby");
const received: string[] = [];
bc1.onmessage = (e) => { received.push("bc1:" + String(e.data)); };
bc2.onmessage = (e) => { received.push("bc2:" + String(e.data)); };
console.log("bc name:", bc1.name, bc2.ref() === bc2, bc2.unref() === bc2);
bc1.postMessage("player-joined");
await new Promise((r) => setTimeout(r, 20));
console.log("bc recv:", received.join(","));
bc1.close();
bc2.close();
