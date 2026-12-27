// Ported for ep9 from Node.js lib/internal/error_serdes.js (serializeError, deserializeError), read
// from the sources of node v24.22.1 (the e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js").
// ep9 changes: no primordials and no internal modules; the form on the way is an object
// { kind, data } in place of a Buffer with the kind in its first byte, so no node:buffer is loaded;
// the file is one function expression.
//
// The completion value is a function (n) -> { serializeError, deserializeError }: an uncaught error
// of a worker, on its way to the 'error' event of the parent (node/worker.rs). n holds
// serialize(v) -> ArrayBuffer (it throws for a value that nobody can clone), deserialize(buffer) and
// inspect(v).
(function (n) {
  'use strict';

  const customInspectSymbol = Symbol.for('nodejs.util.inspect.custom');

  const kSerializedError = 0;
  const kSerializedObject = 1;
  const kInspectedError = 2;
  const kInspectedSymbol = 3;
  const kCustomInspectedObject = 4;
  const kCircularReference = 5;

  const kSymbolStringLength = 'Symbol('.length;

  const { serialize, deserialize, inspect } = n;
  const ObjectPrototypeToString = Object.prototype.toString;

  const errors = {
    __proto__: null,
    Error, TypeError, RangeError, URIError, SyntaxError, ReferenceError, EvalError,
  };

  function TryGetAllProperties(object, target = object, rememberSet) {
    const all = { __proto__: null };
    if (object === null)
      return all;
    Object.assign(all,
                  TryGetAllProperties(Object.getPrototypeOf(object), target, rememberSet));
    const keys = Object.getOwnPropertyNames(object);
    for (let i = 0; i < keys.length; i++) {
      const key = keys[i];
      let descriptor;
      try {
        descriptor = Object.getOwnPropertyDescriptor(object, key);
      } catch { continue; }
      const getter = descriptor.get;
      if (getter && key !== '__proto__') {
        try {
          descriptor.value = Reflect.apply(getter, target, []);
          delete descriptor.get;
          delete descriptor.set;
        } catch {
          // Continue regardless of error.
        }
      }
      if (key === 'cause') {
        descriptor.value = serializeError(descriptor.value, rememberSet);
        all[key] = descriptor;
      } else if ('value' in descriptor &&
              typeof descriptor.value !== 'function' && typeof descriptor.value !== 'symbol') {
        all[key] = descriptor;
      }
    }
    return all;
  }

  function GetConstructors(object) {
    const constructors = [];

    for (let current = object;
      current !== null;
      current = Object.getPrototypeOf(current)) {
      const desc = Object.getOwnPropertyDescriptor(current, 'constructor');
      if (desc?.value) {
        Object.defineProperty(constructors, constructors.length, {
          __proto__: null,
          value: desc.value, enumerable: true,
        });
      }
    }

    return constructors;
  }

  function GetName(object) {
    const desc = Object.getOwnPropertyDescriptor(object, 'name');
    return desc?.value;
  }

  function serializeError(error, rememberSet = new Set()) {
    if (typeof error === 'symbol') {
      return { kind: kInspectedSymbol, data: inspect(error) };
    }

    try {
      if (typeof error === 'object' &&
          Reflect.apply(ObjectPrototypeToString, error, []) === '[object Error]') {
        if (rememberSet.has(error)) {
          return { kind: kCircularReference, data: undefined };
        }
        rememberSet.add(error);

        const constructors = GetConstructors(error);
        for (let i = 0; i < constructors.length; i++) {
          const name = GetName(constructors[i]);
          if (typeof name === 'string' && name in errors) {
            const data = serialize({
              constructor: name,
              properties: TryGetAllProperties(error, error, rememberSet),
            });
            return { kind: kSerializedError, data };
          }
        }
      }
    } catch {
      // Continue regardless of error.
    }
    try {
      if (error != null && customInspectSymbol in error) {
        return { kind: kCustomInspectedObject, data: inspect(error) };
      }
    } catch {
      // Continue regardless of error.
    }
    try {
      return { kind: kSerializedObject, data: serialize(error) };
    } catch {
      // Continue regardless of error.
    }
    return { kind: kInspectedError, data: inspect(error) };
  }

  function deserializeError({ kind, data }) {
    switch (kind) {
      case kSerializedError: {
        const { constructor, properties } = deserialize(data);
        const ctor = errors[constructor];
        Object.defineProperty(properties, Symbol.toStringTag, {
          __proto__: null,
          value: { __proto__: null, value: 'Error', configurable: true },
          enumerable: true,
        });
        if ('cause' in properties && 'value' in properties.cause) {
          properties.cause.value = deserializeError(properties.cause.value);
        }
        return Object.create(ctor.prototype, properties);
      }
      case kSerializedObject:
        return deserialize(data);
      case kInspectedError:
        return data;
      case kInspectedSymbol:
        return Symbol.for(data.slice(kSymbolStringLength, -1));
      case kCustomInspectedObject:
        return {
          __proto__: null,
          [customInspectSymbol]: () => data,
        };
      default:
        return {
          __proto__: null,
          [customInspectSymbol]: () => '[Circular object]',
        };
    }
  }

  return { __proto__: null, serializeError, deserializeError };
})
