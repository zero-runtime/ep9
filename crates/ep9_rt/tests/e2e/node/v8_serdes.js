// node: 24.22.1
// stress-every: 20
// v8.serialize, v8.deserialize and the classes Serializer and Deserializer: the bytes, the errors, the host objects.
const v8 = require('v8');
const util = require('util');
const S = (v) => util.inspect(v, { depth: 3, breakLength: Infinity });
const T = (n, f) => {
  try {
    console.log(n, S(f()));
  } catch (e) {
    console.log(n, e?.name, e?.code, e?.message);
  }
};
for (
  const v of [
    undefined,
    null,
    1,
    -0,
    1.5,
    NaN,
    2 ** 40,
    10n,
    -(2n ** 70n),
    'abc',
    'é',
    '漢',
    true,
    new Date(5),
    /a/gi,
    [1, 2],
    [1, , 3],
    { a: 1, 5: 2 },
    new Map([[1, { b: 2 }]]),
    new Set(['x']),
    Buffer.from('hi'),
    new Uint8Array([1, 2]),
    new Float64Array([1.5]),
    new ArrayBuffer(3),
    new DataView(new ArrayBuffer(4), 1, 2),
    Object(1),
    Object('s'),
    Object(true),
    Object(5n),
    new Float32Array(2),
    Array(5),
    Object.assign([1], { x: 2 }),
    {
      get a() {
        return 7;
      },
    },
  ]
) {
  T('ser ' + S(v), () => {
    const b = v8.serialize(v);
    return [b.toString('hex'), v8.deserialize(b)];
  });
}
for (const v of [() => 1, Symbol('x'), { f() {} }, new WeakMap(), Promise.resolve(1), new Proxy({}, {})]) {
  T(
    'ser bad ' + S(v),
    () => v8.serialize(v),
  );
}
{
  const a = {};
  a.a = a;
  a.b = [a];
  T('cyc', () => {
    const b = v8.deserialize(v8.serialize(a));
    return b.a === b && b.b[0] === b;
  });
}
T('ser none', () => v8.serialize());
for (
  const b of [
    Buffer.alloc(0),
    Buffer.from('ff0f', 'hex'),
    Buffer.from('ff0f6f', 'hex'),
    Buffer.from('00', 'hex'),
    Buffer.from('ff0f22', 'hex'),
    Buffer.from('ff0f2205', 'hex'),
    Buffer.from('fffff0', 'hex'),
    'x',
    null,
    {},
    new Uint8Array([255, 15, 0x54]),
    Buffer.from('ff0f41ffffff0f', 'hex'),
  ]
) T('des ' + S(b), () => v8.deserialize(b));
T('Ser', () => {
  const s = new v8.Serializer();
  s.writeHeader();
  s.writeUint32(5);
  s.writeUint64(1, 2);
  s.writeDouble(1.5);
  s.writeRawBytes(Buffer.from('ab'));
  s.writeValue({ a: 1 });
  const b = s.releaseBuffer();
  const d = new v8.Deserializer(b);
  return [
    b.toString('hex'),
    d.readHeader(),
    d.getWireFormatVersion(),
    d.readUint32(),
    d.readUint64(),
    d.readDouble(),
    String(d.readRawBytes(2)),
    d.readValue(),
    d.buffer === b,
  ];
});
T('Ser call', () => v8.Serializer());
T('Des call', () => v8.Deserializer(Buffer.alloc(1)));
T('Des bad', () => new v8.Deserializer());
T('Des bad2', () => new v8.Deserializer('x'));
T('hdr bad', () => new v8.Deserializer(Buffer.from('00')).readHeader());
T('raw bad', () => new v8.Deserializer(Buffer.from('ab')).readRawBytes(9));
T('u32 bad', () => new v8.Deserializer(Buffer.alloc(0)).readUint32());
T('dbl bad', () => new v8.Deserializer(Buffer.alloc(3)).readDouble());
T('wr raw bad', () => new v8.Serializer().writeRawBytes('x'));
T('rel twice', () => {
  const s = new v8.Serializer();
  s.writeValue(1);
  return [s.releaseBuffer(), s.releaseBuffer()];
});
T('host', () => {
  class H extends v8.Serializer {
    _writeHostObject(o) {
      this.writeUint32(7);
      this.writeRawBytes(Buffer.from('zz'));
    }
    _getDataCloneError(m) {
      return new RangeError('mine ' + m);
    }
  }
  const s = new H();
  s.writeHeader();
  s.writeValue({ b: Buffer.from('q') });
  const b = s.releaseBuffer();
  class D extends v8.Deserializer {
    _readHostObject() {
      return [this.readUint32(), String(this.readRawBytes(2))];
    }
  }
  const d = new D(b);
  d.readHeader();
  const r = d.readValue();
  let e;
  try {
    new H().writeValue(() => 1);
  } catch (x) {
    e = x;
  }
  return [r, e.name, e.message];
});
T('host none', () => {
  const s = new v8.Serializer();
  s.writeValue(Buffer.from('q'));
});
T('Def host', () => {
  const s = new v8.DefaultSerializer();
  s.writeHeader();
  s.writeValue([Buffer.from('q'), new Uint16Array([1])]);
  return new v8.DefaultDeserializer(s.releaseBuffer()).readValue;
});
T('transfer', () => {
  const s = new v8.Serializer();
  const ab = new ArrayBuffer(2);
  s.transferArrayBuffer(3, ab);
  s.writeHeader();
  s.writeValue({ ab });
  const d = new v8.Deserializer(s.releaseBuffer());
  d.readHeader();
  d.transferArrayBuffer(3, new ArrayBuffer(9));
  return d.readValue();
});
T('sab', () => {
  const s = new v8.Serializer();
  s.writeValue(new SharedArrayBuffer(1));
});
T('treat', () => {
  const s = new v8.Serializer();
  s._setTreatArrayBufferViewsAsHostObjects(true);
  s.writeValue(new Uint8Array(1));
});
T('treat bad', () => v8.Serializer.prototype._setTreatArrayBufferViewsAsHostObjects.call({}, true));
for (const a of [[], [1], ['--x-unknown'], ['--stack-size=900'], ['']]) {
  T(
    'flags ' + S(a),
    () => v8.setFlagsFromString(...a),
  );
}
for (const a of [[], [0], [1], ['x'], [1.5]]) T('near ' + S(a), () => v8.setHeapSnapshotNearHeapLimit(...a));
T('cov', () => [v8.takeCoverage(), v8.stopCoverage()]);
T('snap', () => Object.keys(v8.startupSnapshot).join() + v8.startupSnapshot.isBuildingSnapshot());
T('snap add', () => v8.startupSnapshot.addSerializeCallback(() => {}));
T('snap des', () => v8.startupSnapshot.addDeserializeCallback(() => {}));
T('snap main', () => v8.startupSnapshot.setDeserializeMainFunction(() => {}));
