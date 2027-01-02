'use strict';
module.exports = async function* reporter(source) {
  for await (const { type, data } of source) {
    if (type === 'test:pass' || type === 'test:fail') yield `${type} ${data.nesting} ${data.name}\n`;
  }
  yield 'end of the reporter\n';
};
