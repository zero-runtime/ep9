// types that lie: each line must be the same as in node
class Box { v: number; next: Box | null; constructor(v: number, next: Box | null) { this.v = v; this.next = next; } }
type Shape = { kind: "circle"; r: number } | { kind: "square"; side: number };
function area(s: Shape): number { if (s.kind === "circle") return s.r * s.r * 3; return s.side * s.side; }
function plus(a: number, b: number): number { return a + b; }
function twice(a: number): number { return a * 2; }
function sum(l: number[]): number { let s: number = 0; for (let i: number = 0; i < l.length; i++) s += l[i]; return s; }
function sumBox(b: Box | null): number { let s: number = 0; while (b !== null) { s += b.v; b = b.next; } return s; }
function less(a: number, b: number): boolean { return a < b; }
function inc(a: number): number { a++; return a; }
function name(a: string): string { return a.toUpperCase(); }
function at(l: Float64Array, i: number): number { return l[i]; }
const j: any = JSON.parse('{"s":"3","n":4,"z":null,"o":{"kind":"circle","r":"5"},"t":{"kind":"tri"},"l":[1,"2",3,null,true],"e":[]}');
function show(k: string, f: () => unknown): void {
  let t: string;
  try { const v: unknown = f(); t = typeof v + " " + String(v); } catch (e) { t = "throws " + (e instanceof TypeError ? "TypeError" : e instanceof ReferenceError ? "ReferenceError" : "other"); }
  console.log(k + ": " + t);
}
show("plus string", () => plus(j.s, 1));
show("plus null", () => plus(j.z, 1));
show("plus undefined", () => plus(j.missing, 1));
show("twice string", () => twice(j.s));
show("inc string", () => inc(j.s));
show("less strings", () => less("10" as unknown as number, "9" as unknown as number));
show("sum mixed", () => sum(j.l));
show("sum of an object", () => sum(j.o));
show("box string", () => sumBox(new Box(j.s, new Box(1, null))));
show("box undefined next", () => sumBox(new Box(1, j.missing)));
show("area string", () => area(j.o));
show("area other kind", () => area(j.t));
show("area null", () => area(j.z));
show("name number", () => name(j.n));
show("name of array", () => name(j.l));
show("typed array string index", () => at(new Float64Array([7, 8, 9, 10]), j.s));
show("typed array index -1", () => at(new Float64Array([7, 8, 9]), -1));
show("array index out", () => ([1, 2, 3] as number[])[j.n] + 1);
const b: Box = new Box(1, null);
(b as any).v = "x"; show("field string", () => b.v + 1);
(b as any).extra = 5; show("extra field", () => JSON.stringify(b));
delete (b as any).v; show("deleted field", () => b.v);
const arr: number[] = [1, 2, 3];
(arr as any).push("4"); show("pushed string", () => sum(arr));
(arr as any).length = 10; show("holes", () => sum(arr));
show("big int32", () => plus(2147483647, 1));
show("minus zero", () => 1 / twice(-0));
console.log("RESULT end");
