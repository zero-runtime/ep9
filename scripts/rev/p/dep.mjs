export let live = 1;
export const konst = 'k';
export function bump(by) { const old = live; live += by; return old; }
export default class Dep { static make(v) { const d = new Dep(); d.v = v; return d; } get twice() { const t = this.v * 2; return t; } }
let hidden = 5;
export const useHidden = () => { let h = hidden++; return h; };
