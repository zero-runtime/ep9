"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
Object.defineProperty(exports, "x", { enumerable: true, get: function () { return _dep.x; } });
var _dep = require("./dep.cjs");
Object.keys(_dep).forEach(function (key) {
  if (key === "default" || key === "__esModule") return;
  if (key in exports && exports[key] === _dep[key]) return;
  Object.defineProperty(exports, key, { enumerable: true, get: function () { return _dep[key]; } });
});
