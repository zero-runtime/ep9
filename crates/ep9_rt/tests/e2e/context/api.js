// node: 24.22.1
// The members of node:async_hooks: names, lengths, attributes, wrong arguments and wrong receivers.
const a = require('async_hooks');
const t = (f) => {
  try {
    const v = f();
    console.log(typeof v === 'object' ? v?.constructor?.name : v);
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
};
t(() => a.createHook());
t(() => a.createHook(null));
t(() => a.createHook(5));
t(() => a.createHook({init:1}));
t(() => a.createHook({before:1}));
t(() => a.createHook({trackPromises:1}));
t(() => a.createHook({trackPromises:false,promiseResolve(){}}));
t(() => new (a.createHook({}).constructor)());
t(() => new a.AsyncResource());
t(() => new a.AsyncResource("x",null));
t(() => new a.AsyncResource("x",{triggerAsyncId:"q"}));
t(() => new a.AsyncResource("x",{triggerAsyncId:1.5}));
t(() => new a.AsyncResource("x",-2));
t(() => a.AsyncResource("x"));
t(() => new a.AsyncResource(""));
const h=a.createHook({init(){}}).enable();
t(() => new a.AsyncResource(""));h.disable();
const l=new a.AsyncLocalStorage();
t(() => l.getStore.call({}));
t(() => l.getStore.call(5));
t(() => l.run(1));
t(() => l.run(1,5));
t(() => l.run(undefined));
t(() => new a.AsyncLocalStorage(5));
t(() => new a.AsyncLocalStorage(null));
t(() => new a.AsyncLocalStorage([]));
t(() => l.enterWith.call({},3));l.enterWith(9);
t(() => l.getStore.call({}));
t(() => l.enterWith.call({},4));
t(() => new a.AsyncLocalStorage({name:Symbol("q")}));
t(() => new a.AsyncLocalStorage({name:7}).name);
t(() => a.AsyncLocalStorage.bind(3));
t(() => a.AsyncLocalStorage());
t(() => l.exit(3));
t(() => l.exit(() => l.getStore()));
t(() => Object.getOwnPropertyDescriptor(a.AsyncLocalStorage.prototype,"name").get.call({}));
t(() => l.disable.call(5));
t(() => a.AsyncResource.bind(() => {}, 5));
t(() => a.AsyncResource.bind(5));
t(() => a.AsyncResource.bind());
t(() => new a.AsyncResource("x").runInAsyncScope());
t(() => new a.AsyncResource("x").bind());
t(() => a.AsyncResource.prototype.runInAsyncScope.call(undefined));
t(() => a.AsyncResource.prototype.emitDestroy.call({q:1}));
t(() => a.AsyncResource.prototype.emitDestroy.call(undefined));
t(() => a.AsyncResource.prototype.asyncId.call({}));
t(() => a.AsyncResource.prototype.asyncId.call(undefined));
t(() => l.withScope.call(undefined,3));
t(() => {const s=l.withScope(4);const x=l.getStore();s.dispose();s.dispose();const y=l.getStore();const s2=l.withScope(6);s2[Symbol.dispose]();return [x,y,l.getStore(),s[Symbol.dispose].name,s.constructor.name,s.constructor.length].join()});
t(() => new (l.withScope(1).constructor)());
t(() => l.withScope(1).constructor.prototype.dispose.call({}));
const b=a.AsyncResource.bind(function foo(x,y){return [this===globalThis,this===undefined,this&&this.z,x,y].join()});
t(() => b(1,2));
t(() => b.call({z:3},1,2));
t(() => [b.length,b.name,Object.getOwnPropertyNames(b),Object.keys(b)].join());
const b2=new a.AsyncResource("q").bind(function foo(x,y){return [this.z,x,y].join()},{z:8});
t(() => b2(1,2));
t(() => b2.call({z:3},1,2));
t(() => [b2.length,b2.name,Object.getOwnPropertyNames(b2),"prototype" in b2,"prototype" in b].join());
t(() => new b(1).constructor.name);
t(() => b.asyncResource);
t(() => {b.asyncResource=4;return b.asyncResource});
const sn=a.AsyncLocalStorage.snapshot();l.enterWith(77);
t(() => sn(() => l.getStore()));
t(() => sn((...x) => x.join(),1,2,3));
t(() => sn(3));
t(() => [sn.length,sn.name].join());
t(() => sn.asyncResource.constructor.name);
const d=new a.AsyncLocalStorage({defaultValue:"def",name:"nm"});
t(() => [d.name,d.getStore(),d.run(undefined,() => d.getStore()),d.run(1,() => d.getStore()),d.exit(() => d.getStore()),d.getStore()].join("|"));d.enterWith(5);
t(() => d.getStore());d.disable();
t(() => d.getStore());
t(() => l.getStore());
t(() => {class Q extends a.AsyncLocalStorage{getStore(){return 42}};const q=new Q();return [q.run(42,() => "same"),q.run(1,() => a.AsyncLocalStorage.prototype.getStore.call(q)),a.AsyncLocalStorage.prototype.getStore.call(q)].join()});
t(() => {class R extends a.AsyncResource{constructor(){super("R");this.k=1}};const r=new R();return [Object.keys(r),Reflect.ownKeys(r).map(String),r.k,r.asyncId()>0,r.triggerAsyncId(),r.emitDestroy()===r].join()});
t(() => Object.getOwnPropertyNames(a.AsyncResource.prototype).join());
t(() => Object.getOwnPropertyNames(a.createHook({}).constructor.prototype).join());
t(() => Object.keys(a).map((k) => [k,typeof a[k],a[k].length,a[k].name]).join());
for (const [name, c] of [['AsyncLocalStorage', a.AsyncLocalStorage], ['AsyncResource', a.AsyncResource]]) {
  for (const [where, o] of [['static', c], ['prototype', c.prototype]]) {
    for (const k of Reflect.ownKeys(o)) {
      const p = Object.getOwnPropertyDescriptor(o, k);
      console.log(name, where, String(k), p.enumerable, p.writable, p.configurable, typeof p.value, typeof p.value === 'function' && `${p.value.name} ${p.value.length}`, typeof p.get);
    }
  }
}
