// process.exitCode and process.exit(code) take a safe integer only: a larger one is
// ERR_OUT_OF_RANGE with node's text (an integer above 2^32 in size shows '_' groups). An
// integer out of the int32 range reads back as its low 32 bits.
for (const v of [2 ** 53, -(2 ** 53), 2 ** 63 + 2 ** 11, 1e300, -1e21, '9007199254740993']) {
  try {
    process.exitCode = v;
    print('set', process.exitCode);
  } catch (e) {
    print(e.name, e.code, e.message);
  }
  try {
    process.exit(v);
  } catch (e) {
    print('exit', e.name, e.code, e.message);
  }
}
process.exitCode = 2 ** 53 - 1;
print('max', process.exitCode);
process.exitCode = -(2 ** 53 - 1);
print('min', process.exitCode);
process.exitCode = 2 ** 40 + 7;
print('2^40+7', process.exitCode);
process.exitCode = 0;
