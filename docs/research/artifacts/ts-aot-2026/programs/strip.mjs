// Writes js/ and js-declare/ (see build.sh).
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

for (const file of readdirSync("ts")) {
  const source = readFileSync(`ts/${file}`, "utf8");
  let inClass = false;
  const declared = source
    .split("\n")
    .map((line) => {
      if (/^(abstract )?class /.test(line)) inClass = true;
      if (line.startsWith("}")) inClass = false;
      return inClass && /^ {2}(readonly )?\w+: [^=;(]+;$/.test(line) ? line.replace("  ", "  declare ") : line;
    })
    .join("\n");
  const name = file.replace(/\.ts$/, ".js");
  writeFileSync(`js/${name}`, stripTypeScriptTypes(source));
  writeFileSync(`js-declare/${name}`, stripTypeScriptTypes(declared));
}
