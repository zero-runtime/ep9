// Everyday text work: build with +=, split, join, indexOf, replace. All text is ASCII.
const ROUNDS = 5;
const WORDS = 200000;

const LIST: string[] = [
  "the", "river", "runs", "past", "a", "small", "house", "where", "nobody", "lives",
  "in", "winter", "but", "every", "summer", "children", "come", "to", "swim", "and",
  "their", "voices", "carry", "over", "water", "until", "evening", "falls", "quietly", "again",
];

// A small random number maker on 32-bit whole numbers. The high bits are the good ones: use (x >> 8).
function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

function hashText(text: string): number {
  let h = 0;
  for (let i = 0; i < text.length; i++) {
    h = (h * 31 + text.charCodeAt(i)) | 0;
  }
  return h;
}

function build(seed: number): string {
  let text = "";
  let x = 7 + seed;
  for (let i = 0; i < WORDS; i++) {
    x = next(x);
    text += LIST[(x >> 8) % LIST.length];
    if (i % 16 === 15) {
      text += " " + i;
    }
    text += " ";
  }
  return text;
}

function splitJoin(text: string): string {
  const words = text.split(" ");
  const kept: string[] = [];
  for (const word of words) {
    if (word.length > 3) {
      kept.push(word);
    }
  }
  return kept.join("-");
}

function countOf(text: string, needle: string): number {
  let count = 0;
  let at = text.indexOf(needle);
  while (at >= 0) {
    count++;
    at = text.indexOf(needle, at + 1);
  }
  return count;
}

function search(text: string): number {
  let total = 0;
  for (const word of LIST) {
    total = (total * 3 + countOf(text, word)) | 0;
  }
  return total;
}

function replaceWords(text: string): string {
  let out = text.replaceAll("river", "lake");
  out = out.replaceAll("the", "one");
  out = out.replaceAll("children", "people from the town");
  return out.replace("winter", "spring");
}

for (let round = 0; round < ROUNDS; round++) {
  const texts: string[] = [];
  const start = performance.now();
  let built = 0;
  for (let i = 0; i < 5; i++) {
    const text = build(round * 5 + i);
    built = (built * 7 + hashText(text)) | 0;
    texts.push(text);
  }
  const t1 = performance.now();
  let joined = 0;
  for (const text of texts) {
    joined = (joined * 7 + hashText(splitJoin(text))) | 0;
  }
  const t2 = performance.now();
  let found = 0;
  for (const text of texts) {
    found = (found * 7 + search(text)) | 0;
  }
  const t3 = performance.now();
  let replaced = 0;
  for (const text of texts) {
    replaced = (replaced * 7 + hashText(replaceWords(text))) | 0;
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part build " + round + " " + (t1 - start).toFixed(4));
  console.log("part splitjoin " + round + " " + (t2 - t1).toFixed(4));
  console.log("part indexof " + round + " " + (t3 - t2).toFixed(4));
  console.log("part replace " + round + " " + (end - t3).toFixed(4));
  console.log("result " + round + " " + built + " " + joined + " " + found + " " + replaced);
}
