type Order<T> = (a: T, b: T) => number;
export const by = <T>(key: (x: T) => number): Order<T> => (a, b) => key(a) - key(b);
export function sort<T>(list: readonly T[], order: Order<T>): T[] { return [...list].sort(order); }
