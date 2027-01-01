import type { Circle, Square, Group } from './shapes.ts';
export interface Visitor<R> { circle(c: Circle): R; square(s: Square): R; group(g: Group): R; }
export interface Shape { accept<R>(v: Visitor<R>): R; }
