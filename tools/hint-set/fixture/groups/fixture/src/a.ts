// TS forms that the join keys as ep9-typecheck keys them (lane plan risk 1). A clean file: no
// type error. Every core value node here must join (scripts/hint-set-run.sh fixture).
export class Box<T> {
  #v: T;
  static count = 0;
  constructor(v: T) {
    this.#v = v;
    Box.count++;
  }
  get v(): T {
    return this.#v;
  }
  set v(x: T) {
    this.#v = x;
  }
  has(o: object): boolean {
    return #v in o;
  }
}

export enum Color {
  Red = 1,
  Green = Red << 1,
}

export namespace NS {
  export const k = 2;
}

interface Opt {
  a?: { b: number };
}

const o: Opt = { a: { b: 1 } };
export const chain = o.a?.b ?? 0;
export const nn = o.a!.b;
let n = 1;
n += 2;
n &&= 3;
n ||= 4;
++n;
n--;
export const t = typeof n;
export const u = void n;
const rec: { x?: number } = { x: 1 };
delete rec.x;
const tag = (s: TemplateStringsArray, ...xs: number[]): string => s.join("") + xs.length;
export const tt = tag`a${n}b`;
export const ac = [1, 2] as const;
export const sat = { k: 1 } satisfies Record<string, number>;
export const cast = <number>n;
const b = new Box<number>(1);
b.v = b.v + 1;
export const obj = {
  m(): number {
    return 1;
  },
  get g(): number {
    return 2;
  },
  f: function (): number {
    return 3;
  },
};
export function decl(x = 1, ...rest: number[]): number {
  return x + rest.length;
}
export const later = async (): Promise<number> => await Promise.resolve(n);
export const pick = n > 2 ? NS.k : Color.Green;
export const list = [...[n], (n as number) * 2];
