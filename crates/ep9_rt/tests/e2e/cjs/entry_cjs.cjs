// A .cjs entry runs as CommonJS (rule R4).
print('cjs entry', typeof require, this === module.exports, typeof module.id);
