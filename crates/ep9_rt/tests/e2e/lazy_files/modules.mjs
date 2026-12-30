// Modules whose functions compile at their first call: imports, exports, cells, import.meta.
import { a, bump, late, shared, K, make, default as main, ns2, getA } from "./lib/names.mjs";
import * as ns from "./lib/names.mjs";
const show = (...v) => print(v.map(String).join(" "));
const tried = (f) => { try { return f(); } catch (e) { return `${e.name}: ${e.message}`; } };

const read = () => [a, late(), typeof K, ns.a, ns2 === ns].join();
const write = () => { a = 1; };
const writeName = function () { try { ns.a = 1; } catch (e) { return e.name; } };
show(read(), bump(), read(), tried(write), writeName(), getA());
show(tried(() => soon), tried(() => Soon), typeof hoisted, hoisted());
export let soon = 1; export class Soon { name() { return () => [soon, Soon.name]; } }
function hoisted() { return () => soon; }
show(soon, new Soon().name()(), hoisted()());
export const url = () => import.meta.url.split("/").slice(-2).join("/");
show(url(), main(), main.name, shared().url());
show([...ns[Symbol.toStringTag]].join(""), Object.keys(ns).join());
const at = await (async () => { const m = await import("./lib/names.mjs"); return () => m.make(2)(); })();
show(at(), make(3)(), this === undefined, (() => this)());
{ let a = "inner"; const f = () => a; show(f(), (() => { const g = () => ns.a + a; return g(); })()); }
