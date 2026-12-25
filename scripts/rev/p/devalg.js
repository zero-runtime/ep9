class C { constructor() { this.a = 9; } m() { return eval('debugger; this.a'); } }
new C().m(); console.log('leak', typeof globalThis.zz9);
eval('let zz9 = 12; debugger; console.log("in", zz9);'); console.log('leak', typeof globalThis.zz9);
