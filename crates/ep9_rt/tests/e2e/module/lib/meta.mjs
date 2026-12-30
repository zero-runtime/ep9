export const url = import.meta.url.slice(-20); const { filename } = import.meta; export const name = filename.split(/[\\/]/).pop(); export const next = import.meta.resolve("./x.mjs").slice(-10);
