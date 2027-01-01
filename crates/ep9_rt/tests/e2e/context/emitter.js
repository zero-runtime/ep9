// node: 24.22.1
// EventEmitterAsyncResource of node:events.
const EE = require("events"); const { EventEmitterAsyncResource: X } = EE; const { AsyncLocalStorage, executionAsyncId, createHook } = require("async_hooks");
const t = (f) => { try { console.log(f()); } catch (e) { console.log(e.name, e.code, e.message); } };
console.log(X === EE.EventEmitterAsyncResource, X.name, X.length, Object.keys(EE), Object.getOwnPropertyDescriptor(EE, "EventEmitterAsyncResource"));
console.log(Reflect.ownKeys(X), Reflect.ownKeys(X.prototype), Object.getPrototypeOf(X) === EE);
t(() => new X());
t(() => new X({}));
t(() => new X({ name: 5 }));
t(() => X());
t(() => X.prototype.asyncId);
t(() => X.prototype.emit("x"));
t(() => new X({ name: "a", triggerAsyncId: -5 }));
const A = new AsyncLocalStorage(); let e; A.run("in", () => { e = new X({ name: "Thing" }); }); e.on("a", function (...x) { console.log("ev", this === e, x, A.getStore(), executionAsyncId() === e.asyncId); });
A.run("out", () => console.log(e.emit("a", 1, 2), e.emit("zz"), A.getStore())); console.log(e.triggerAsyncId, e.asyncResource.eventEmitter === e, e.asyncResource.constructor.name, e.asyncResource instanceof require("async_hooks").AsyncResource);
class S extends X {} const s = new S(); console.log(s.asyncResource.constructor.name, typeof s.asyncId); const s2 = new X("str"); console.log(s2 instanceof EE, s2.emitDestroy(), Object.keys(s2));
t(() => s2.emitDestroy());
const h = createHook({ init(i, t) { console.log("init", t); } }).enable(); new S(); new X("nn"); new S({ name: "q" }); h.disable();
t(() => e.emit("error", new Error("bad")));
A.run("out", () => { try { e.once("b", () => { throw new TypeError("lis"); }); e.emit("b"); } catch (x) { console.log(x.message, A.getStore(), executionAsyncId()); } });
