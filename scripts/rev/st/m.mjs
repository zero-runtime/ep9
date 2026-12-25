#!/usr/bin/env node
import { readFileSync } from "node:fs";
export const k = 1;
const g = () => {
  return k;
};
if (g()) {
  g();
}
export default function () { return g(); }
await 0;
g();
