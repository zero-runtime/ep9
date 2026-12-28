// Ported for ep9 from Node.js lib/internal/modules/customization_hooks.js and from the parts of
// lib/internal/modules/esm/{loader,module_job,load,get_format,translators,assert}.js that a program with
// hooks can see. Read from the sources in the node v24.22.1 binary (the e2e reference node). MIT
// (THIRD-PARTY-LICENSE, "Node.js"):
//
// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// The hooks of module.registerHooks(), for `require` (module.js calls the 2 chains) and for `import`:
//
//   import(x), require() of an ES module        the VM (HH-13) or module.js, before a module loads
//     link: for each request, in the order of the text, depth first (node's syncLink):
//       the resolve chain ─► a URL ─► a module that has passed before? ─► next request
//       the load chain ─► { format, source } ─► the loader in Rust keeps the unit, the text or the names
//     then the VM loads the same graph: the loader answers each question from what it kept. No JS code
//     runs in the VM's own walk.
//
// ep9 changes: no primordials, no debug log, no asynchronous hooks (module.register), and no
// WebAssembly. The graph is walked before the modules have records, so a module that fails to link has
// run its hooks for all that it imports.
//
// The completion value is a function (n, internal) -> the exports for module.js.
(function (n, internal) {
  'use strict';

  const {
    codes: { ERR_INVALID_ARG_TYPE },
    determineSpecificType,
    makeNodeErrorWithCode,
    validateFunction,
    validateString,
  } = n.errors();
  const {
    ERR_METHOD_NOT_IMPLEMENTED,
    ERR_UNKNOWN_BUILTIN_MODULE,
    ERR_UNKNOWN_MODULE_FORMAT,
    canBeRequiredByUsers,
    emplace,
    fieldsOf,
    findLongestRegisteredExtension,
    kFormat,
    loadSource,
    normalizeRequirableId,
    resolveForCJSWithHooks,
  } = internal;
  const { isAnyArrayBuffer, isArrayBufferView } = n.load('node:util/types');
  const { isAbsolute } = n.load('node:path');
  const { pathToFileURL, fileURLToPath, URL } = n.load('node:url');

  const ERR_INVALID_RETURN_PROPERTY_VALUE = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_RETURN_PROPERTY_VALUE',
    (input, name, prop, value) => `Expected ${input} to be returned for the "${prop}" from the` +
      ` "${name}" hook but got ${determineSpecificType(value)}.`);
  const ERR_IMPORT_ATTRIBUTE_MISSING = makeNodeErrorWithCode(TypeError, 'ERR_IMPORT_ATTRIBUTE_MISSING',
    (url, key, value) => `Module "${url}" needs an import attribute of "${key}: ${value}"`);
  const ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE = makeNodeErrorWithCode(TypeError,
    'ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE', (url, type) => `Module "${url}" is not of type "${type}"`);
  const ERR_IMPORT_ATTRIBUTE_UNSUPPORTED = makeNodeErrorWithCode(TypeError, 'ERR_IMPORT_ATTRIBUTE_UNSUPPORTED',
    (attribute, value, url) => `Import attribute "${attribute}" with value "${value}" is not supported` +
      (url === undefined ? '' : ` in ${url}`));
  const ERR_UNSUPPORTED_ESM_URL_SCHEME = makeNodeErrorWithCode(Error, 'ERR_UNSUPPORTED_ESM_URL_SCHEME',
    (url, supported) => {
      let msg = `Only URLs with a scheme in: ${supported} are supported by the default ESM loader`;
      if (n.windows && url.protocol.length === 2) {
        msg += '. On Windows, absolute paths must be valid file:// URLs';
      }
      return `${msg}. Received protocol '${url.protocol}'`;
    });
  const ERR_INVALID_URL = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_URL', () => 'Invalid URL');

  // ---- customization_hooks.js -------------------------------------------------------------------------

  // Use arrays for better insertion and iteration performance, we don't care
  // about deletion performance as much.
  const resolveHooks = [];
  const loadHooks = [];
  const hookId = Symbol('kModuleHooksIdKey');
  let nextHookId = 0;

  class ModuleHooks {
    constructor(resolve, load) {
      this[hookId] = Symbol(`module-hook-${nextHookId++}`);
      // Always initialize all hooks, if it's unspecified it'll be an owned undefined.
      this.resolve = resolve;
      this.load = load;

      if (resolve) {
        resolveHooks.push(this);
      }
      if (load) {
        loadHooks.push(this);
      }

      Object.freeze(this);
    }

    deregister() {
      const id = this[hookId];
      let index = resolveHooks.findIndex((hook) => hook[hookId] === id);
      if (index !== -1) {
        resolveHooks.splice(index, 1);
      }
      index = loadHooks.findIndex((hook) => hook[hookId] === id);
      if (index !== -1) {
        loadHooks.splice(index, 1);
      }
    }
  }

  function registerHooks(hooks) {
    const { resolve, load } = hooks;
    if (resolve) {
      validateFunction(resolve, 'hooks.resolve');
    }
    if (load) {
      validateFunction(load, 'hooks.load');
    }
    return new ModuleHooks(resolve, load);
  }

  function convertCJSFilenameToURL(filename) {
    if (!filename) { return filename; }
    let normalizedId = filename;
    if (filename.startsWith('node:')) {
      normalizedId = filename.slice(5);
    }
    if (canBeRequiredByUsers(normalizedId)) {
      return `node:${normalizedId}`;
    }
    // Handle the case where filename is neither a path, nor a built-in id,
    // which is possible via monkey-patching.
    if (isAbsolute(filename)) {
      return pathToFileURL(filename).href;
    }
    return filename;
  }

  function convertURLToCJSFilename(url) {
    if (!url) { return url; }
    const builtinId = normalizeRequirableId(url);
    if (builtinId) {
      return builtinId;
    }
    if (url.startsWith('file://')) {
      return fileURLToPath(url);
    }
    return url;
  }

  // (ep9) A file name ─► { url, filename }: its URL, and later the file name of that URL (another text for
  // `/a/../b.js`). The two functions above give the same each time, and with hooks each `require` of a file
  // needs both.
  const conversions = new Map();

  function conversionOf(filename) {
    let known = conversions.get(filename);
    if (known === undefined) {
      known = { url: convertCJSFilenameToURL(filename), filename: undefined };
      conversions.set(filename, known);
    }
    return known;
  }

  // Convert a list of hooks into a function that can be used to do an operation through
  // a chain of hooks. If any of the hook returns without calling the next hook, it
  // must return shortCircuit: true to stop the chain from continuing to avoid
  // forgetting to invoke the next hook by mistake.
  function buildHooks(hooks, name, defaultStep, validate, mergedContext) {
    let lastRunIndex = hooks.length;
    // Helper function to wrap around invocation of user hook or the default step
    // in order to fill in missing arguments or check returned results.
    // Due to the merging of the context, this must be a closure.
    function wrapHook(index, userHookOrDefault, next) {
      return function nextStep(arg0, context) {
        lastRunIndex = index;
        if (context && context !== mergedContext) {
          Object.assign(mergedContext, context);
        }
        const hookResult = userHookOrDefault(arg0, mergedContext, next);
        if (lastRunIndex > 0 && lastRunIndex === index && !hookResult.shortCircuit) {
          throw new ERR_INVALID_RETURN_PROPERTY_VALUE('true', name, 'shortCircuit',
                                                      hookResult.shortCircuit);
        }
        return validate(arg0, mergedContext, hookResult);
      };
    }
    const chain = [wrapHook(0, defaultStep)];
    for (let i = 0; i < hooks.length; ++i) {
      const wrappedHook = wrapHook(i + 1, hooks[i][name], chain[i]);
      chain.push(wrappedHook);
    }
    return chain[chain.length - 1];
  }

  function validateResolve(specifier, context, result) {
    const { url, format, importAttributes } = result;
    if (typeof url !== 'string') {
      throw new ERR_INVALID_RETURN_PROPERTY_VALUE('a URL string', 'resolve', 'url', url);
    }

    if (format && typeof format !== 'string') {
      throw new ERR_INVALID_RETURN_PROPERTY_VALUE('a string', 'resolve', 'format', format);
    }

    if (importAttributes && typeof importAttributes !== 'object') {
      throw new ERR_INVALID_RETURN_PROPERTY_VALUE('an object', 'resolve', 'importAttributes', importAttributes);
    }

    return {
      __proto__: null,
      url,
      format,
      importAttributes,
    };
  }

  function validateLoadStrict(url, context, result) {
    validateSourceStrict(url, context, result);
    validateFormat(url, context, result);
    return result;
  }

  function validateLoadSloppy(url, context, result) {
    const { source, format } = result;
    // Accommodate the quirk in defaultLoad used by asynchronous loader hooks
    // which sets source to null for commonjs.
    if (format !== 'commonjs' || source != null) {
      validateSourceStrict(url, context, result);
    }
    validateFormat(url, context, result);
    return result;
  }

  function validateSourceStrict(url, context, result) {
    const { source, format } = result;
    // To align with module.register(), the load hooks are still invoked for
    // the builtins even though the default load step only provides null as source,
    // and any source content for builtins provided by the user hooks are ignored.
    if (!url.startsWith('node:') &&
      typeof result.source !== 'string' &&
        !isAnyArrayBuffer(source) &&
        !isArrayBufferView(source) &&
        format !== 'addon') {
      throw new ERR_INVALID_RETURN_PROPERTY_VALUE(
        'a string, an ArrayBuffer, or a TypedArray', 'load', 'source', source);
    }
  }

  function validateFormat(url, context, result) {
    const { format } = result;
    if (typeof format !== 'string' && format !== undefined) {
      throw new ERR_INVALID_RETURN_PROPERTY_VALUE('a string', 'load', 'format', format);
    }
  }

  class ModuleResolveContext {
    constructor(parentURL, importAttributes, conditions) {
      this.parentURL = parentURL;
      this.importAttributes = importAttributes;
      this.conditions = conditions;
    }
  }

  class ModuleLoadContext {
    constructor(format, importAttributes, conditions) {
      this.format = format;
      this.importAttributes = importAttributes;
      this.conditions = conditions;
    }
  }

  const { parse: parseJSON } = JSON;
  let decoder;
  const decode = (source) => (decoder ??= new n.TextDecoder()).decode(source);

  function loadWithHooks(url, originalFormat, importAttributes, conditions, defaultLoad, validateLoad) {
    const context = new ModuleLoadContext(originalFormat, importAttributes, conditions);
    if (loadHooks.length === 0) {
      return defaultLoad(url, context);
    }

    const runner = buildHooks(loadHooks, 'load', defaultLoad, validateLoad, context);

    const result = runner(url, context);
    const { source, format } = result;
    if (!isAnyArrayBuffer(source) && !isArrayBufferView(source)) {
      return result;
    }

    switch (format) {
      // Text formats:
      case undefined:
      case 'module':
      case 'commonjs':
      case 'json':
      case 'module-typescript':
      case 'commonjs-typescript':
      case 'typescript': {
        result.source = decode(source);
        break;
      }
      default:
        break;
    }
    return result;
  }

  function resolveWithHooks(specifier, parentURL, importAttributes, conditions, defaultResolve) {
    const context = new ModuleResolveContext(parentURL, importAttributes, conditions);
    if (resolveHooks.length === 0) {
      return defaultResolve(specifier, context);
    }

    const runner = buildHooks(resolveHooks, 'resolve', defaultResolve, validateResolve, context);

    return runner(specifier, context);
  }

  // ---- esm/resolve.js, esm/load.js, esm/get_format.js, esm/assert.js -------------------------------------

  // The conditions of `import`.
  const addonConditions = n.addons ? ['node-addons'] : [];
  const importConditions = Object.freeze(['node', 'import', 'module-sync', ...addonConditions]);

  // `used.default`: this step ran.
  function resolveSync(used, parentURL, specifier, importAttributes) {
    return resolveWithHooks(specifier, parentURL, importAttributes, importConditions,
      function defaultResolve(specifier, context) {
        used.default = true;
        let { parentURL, conditions } = context;
        if (parentURL !== undefined && typeof parentURL !== 'string' && !internal.isURL(parentURL)) {
          throw new ERR_INVALID_ARG_TYPE('parentURL', ['string', 'URL'], parentURL);
        }
        if (conditions === importConditions || conditions === undefined) {
          conditions = undefined;
        } else if (!Array.isArray(conditions)) {
          throw new (n.errors().codes.ERR_INVALID_ARG_VALUE)('conditions', conditions, 'expected an array');
        }
        const { 0: url, 1: format } = n.resolveImport(
          `${specifier}`, parentURL === undefined ? undefined : `${parentURL}`, conditions);
        return { __proto__: null, url, format };
      });
  }

  function getSourceSync(url) {
    const { protocol, href } = url;
    if (protocol === 'file:') {
      return n.load('node:fs').readFileSync(fileURLToPath(url));
    }
    if (protocol === 'data:') {
      const bytes = n.dataBytes(href);
      if (bytes === undefined) {
        const error = new ERR_INVALID_URL();
        error.input = href;
        throw error;
      }
      return n.load('node:buffer').Buffer.from(bytes, 'latin1');
    }
    throw new ERR_UNSUPPORTED_ESM_URL_SCHEME(url, 'file and data');
  }

  function mimeToFormat(mime) {
    if (/^\s*(text|application)\/javascript\s*(;\s*charset=utf-?8\s*)?$/i.exec(mime) !== null) {
      return 'module';
    }
    if (mime === 'application/json') { return 'json'; }
    if (mime === 'application/wasm') { return 'wasm'; }
    return null;
  }

  function defaultGetFormat(url, source) {
    if (url.protocol === 'data:') {
      const { 1: mime } = /^([^/]+\/[^;,]+)(?:;[^,]*)?,/.exec(url.pathname) || [null, null];
      return mimeToFormat(mime);
    }
    return n.formatOf(fileURLToPath(url), typeof source === 'string' ? source : decode(source));
  }

  const typeOfFormat = {
    __proto__: null,
    addon: 'javascript',
    builtin: 'javascript',
    commonjs: 'javascript',
    json: 'json',
    module: 'javascript',
    text: 'text',
    wasm: 'javascript',
  };

  function validateAttributes(url, format, importAttributes = { __proto__: null }) {
    const keys = Object.keys(importAttributes);
    for (let i = 0; i < keys.length; i++) {
      if (keys[i] !== 'type') {
        throw new ERR_IMPORT_ATTRIBUTE_UNSUPPORTED(keys[i], importAttributes[keys[i]], url);
      }
    }
    const validType = typeOfFormat[format];
    const given = Object.prototype.hasOwnProperty.call(importAttributes, 'type');
    if (validType === undefined || (validType === 'javascript' ? !given : importAttributes.type === validType)) {
      return;
    }
    if (!given) {
      throw new ERR_IMPORT_ATTRIBUTE_MISSING(url, 'type', validType);
    }
    const { type } = importAttributes;
    validateString(type, 'type');
    if (type !== 'json' && type !== 'text') {
      throw new ERR_IMPORT_ATTRIBUTE_UNSUPPORTED('type', type, url);
    }
    throw new ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE(url, type);
  }

  function defaultLoadSync(url, context) {
    const { importAttributes } = context;
    let { format, source } = context;

    const urlInstance = new URL(url);
    const { protocol } = urlInstance;
    if (protocol !== 'file:' && protocol !== 'data:' && protocol !== 'node:' &&
        protocol !== 'https:' && protocol !== 'http:') {
      throw new ERR_UNSUPPORTED_ESM_URL_SCHEME(urlInstance, 'file, data, and node');
    }

    if (protocol === 'node:') {
      source = null;
      format ??= 'builtin';
    } else if (format === 'addon') {
      // Skip loading addon file content. It must be loaded with dlopen from file system.
      source = null;
    } else {
      source ??= getSourceSync(urlInstance);
      // Now that we have the source for the module, run `defaultGetFormat` to detect its format.
      // (ep9 has text modules without the flag of node.)
      format ??= importAttributes?.type === 'text' ? 'text' : defaultGetFormat(urlInstance, source);
    }
    validateAttributes(url, format, importAttributes);

    return {
      __proto__: null,
      format,
      responseURL: url,
      source,
    };
  }

  // ---- the walk over the graph (esm/loader.js, esm/module_job.js, esm/translators.js) -------------------

  // `url\0type` ─► { name, type, needs }: the modules that the hooks have seen. `needs`: the modules that
  // it imports, while the walk that found it runs.
  const seen = new Map();
  // name ─► what the CommonJS translator of node keeps.
  const commonjs = new Map();

  function urlToFilename(url) {
    if (url?.startsWith('file://')) {
      let urlObj;
      try {
        urlObj = new URL(url);
      } catch {
        // Not a proper URL, return as-is as the cache key.
        return url;
      }
      try {
        return fileURLToPath(urlObj);
      } catch {
        // This is generally only possible when the URL is provided by a custom loader.
        // Just use the path and ignore whether it's absolute or not as there's no such
        // requirement for CJS cache.
        return urlObj.pathname;
      }
    }
    // Not a file URL, return as-is.
    return url;
  }

  function stringify(body) {
    if (typeof body === 'string') { return body; }
    if (isArrayBufferView(body) || isAnyArrayBuffer(body)) {
      return decode(body);
    }
    throw new ERR_INVALID_RETURN_PROPERTY_VALUE(
      'string, array buffer, or typed array', 'load', 'source', body);
  }

  function cjsPreparseModuleExports(filename, source, format) {
    const module = emplace(filename);
    const own = fieldsOf(module);
    if (own.exportNames !== undefined) {
      return { module, exportNames: own.exportNames };
    }

    if (source === undefined) {
      ({ source } = loadSource(module, filename, format));
    }
    own.source = source;

    const { 0: names, 1: reexports } = n.scan(`${source}`);
    const exportNames = new Set(names);

    // Set first for cycles.
    own.exportNames = exportNames;

    // If there are any re-exports e.g. `module.exports = { ...require(...) }`,
    // pre-parse the dependencies to find transitively exported names.
    for (let i = 0; i < reexports.length; i++) {
      let resolved;
      let format;
      try {
        ({ format, filename: resolved } =
          resolveForCJSWithHooks(reexports[i], module, false, { __proto__: null, shouldSkipModuleHooks: false }));
      } catch {
        continue;
      }

      if (format === 'commonjs' ||
        (!normalizeRequirableId(resolved) && findLongestRegisteredExtension(resolved) === '.js')) {
        const { exportNames: reexportNames } = cjsPreparseModuleExports(resolved, undefined, format);
        for (const name of reexportNames) {
          exportNames.add(name);
        }
      }
    }

    return { module, exportNames };
  }

  // Gives the module to the loader in Rust: { name, type, requests }, with the `type` that the VM gets.
  function translate(url, resolved, used, importAttributes) {
    const loaded = loadWithHooks(url, resolved.format, importAttributes, importConditions,
                                 defaultLoadSync, validateLoadSloppy);
    const { format } = loaded;
    if (format == null) {
      const dataUrl = /^data:([^/]+\/[^;,]+)(?:;[^,]*)?,/.exec(url);
      throw new ERR_UNKNOWN_MODULE_FORMAT(dataUrl ? dataUrl[1] : format, url);
    }
    // A hook can give a text for a built-in module: that one is another module.
    const name = n.nameOf(url, format !== 'builtin');
    switch (format) {
      case 'module':
      case 'module-typescript':
        return {
          name,
          type: undefined,
          requests: n.giveModule(name, url, stringify(loaded.source), format === 'module-typescript'),
        };
      case 'commonjs':
      case 'commonjs-typescript': {
        const filename = urlToFilename(url);
        let { source } = loaded;
        try {
          // In case the source was not provided by the `load` step, we need fetch it now.
          source = stringify(source ?? getSourceSync(new URL(url)));
          if (format === 'commonjs-typescript') {
            source = n.withoutTypes(source, filename);
          }
        } catch {
          // Continue regardless of error.
        }
        const { module, exportNames } = cjsPreparseModuleExports(filename, source, format);
        commonjs.set(name, { module, filename, source, format, url, resolved: !used.default });
        n.giveCommonJS(name, url, [...exportNames]);
        break;
      }
      case 'json':
      case 'text': {
        const text = stringify(loaded.source);
        // node parses here, so a bad text fails before the graph is complete, and the next import runs the
        // hooks again. (The VM parses the text once more, for its module.)
        if (format === 'json') {
          try {
            parseJSON(text.charCodeAt(0) === 0xFEFF ? text.slice(1) : text);
          } catch (error) {
            error.message = `${urlToFilename(url)}: ${error.message}`;
            throw error;
          }
        }
        n.giveText(name, url, format, text);
        return { name, type: format, requests: [] };
      }
      case 'builtin':
        if (!url.startsWith('node:') || !canBeRequiredByUsers(url.slice(5))) {
          throw new ERR_UNKNOWN_BUILTIN_MODULE(url);
        }
        n.giveBuiltin(name);
        break;
      case 'addon': {
        if (loaded.source !== null) {
          throw new ERR_INVALID_RETURN_PROPERTY_VALUE('null', 'load', 'source', loaded.source);
        }
        const filename = urlToFilename(url);
        const module = emplace(filename);
        commonjs.set(name, { module, filename, format, url, resolved: true });
        n.giveAddon(name, url);
        break;
      }
      case 'wasm':
        throw new ERR_METHOD_NOT_IMPLEMENTED(`import of the format '${format}' (${url})`);
      default:
        throw new ERR_UNKNOWN_MODULE_FORMAT(format, url);
    }
    return { name, type: undefined, requests: [] };
  }

  // A walk failed with the modules `open`: they go through the hooks again at the next try, and each module of
  // the walk that imports one of them too (it is complete itself: a part of a cycle).
  function forget(given, open) {
    const again = new Set(open);
    for (let more = true; more;) {
      more = false;
      // (A module comes behind the first one that imports it.)
      for (let i = given.length - 1; i >= 0; i--) {
        const { target } = given[i];
        if (!again.has(target) && target.needs.some((to) => again.has(to))) {
          again.add(target);
          more = true;
        }
      }
    }
    for (const { key, target } of given) {
      if (again.has(target)) {
        seen.delete(key);
        n.forget(target.name);
      }
    }
  }

  // Walks from the requests of one module: [specifier, attributes, …]. The type of the module of each
  // request goes to `tell(module, index, type)`, the answers for the first module to `answer`.
  function walk(name, url, requests, tell, answer) {
    const open = [{ target: undefined, name, url, requests, next: 0 }];
    // The modules that this walk gives to the loader: { key, target }.
    const given = [];
    // The answers for the first module count only if the walk ends.
    const answers = [];
    try {
      while (open.length !== 0) {
        const frame = open[open.length - 1];
        const { requests, next } = frame;
        if (next === requests.length) {
          open.pop();
          continue;
        }
        frame.next += 2;
        const specifier = requests[next];
        const attributes = requests[next + 1];
        const used = { default: false };
        const resolved = resolveSync(used, frame.url, specifier, attributes);
        const importAttributes = resolved.importAttributes ?? attributes;
        const { type } = importAttributes;
        const key = `${resolved.url}\0${type}`;
        let target = seen.get(key);
        if (target === undefined) {
          target = n.loaded(resolved.url, type);
          if (target === undefined) {
            const { name, type, requests } = translate(resolved.url, resolved, used, importAttributes);
            target = { name, type, needs: [] };
            seen.set(key, target);
            given.push({ key, target });
            if (requests.length !== 0) {
              open.push({ target, name, url: resolved.url, requests, next: 0 });
            }
          } else {
            target = { name: target, type, needs: undefined };
          }
        }
        if (frame.target === undefined) {
          answers.push([specifier, target.name]);
        } else {
          frame.target.needs.push(target);
          n.answer(frame.name, specifier, target.name);
        }
        tell(frame.name, next / 2, target.type);
      }
    } catch (error) {
      forget(given, open.map((frame) => frame.target));
      throw error;
    }
    for (const { target } of given) {
      target.needs = [];
    }
    for (const { 0: specifier, 1: target } of answers) {
      answer(name, specifier, target);
    }
  }

  // import(): the type of the module, '' for JavaScript.
  function link(referrer, specifier, attributes) {
    let type;
    walk(referrer, n.urlOf(referrer), [specifier, attributes], (name, index, found) => {
      if (name === referrer && index === 0) {
        type = found;
      } else {
        n.setType(name, index, found);
      }
    }, n.answerImport);
    return type ?? '';
  }

  // require() of an ES module: the file itself went through the hooks of `require`.
  function linkRequired(filename, source, typescript) {
    const url = convertCJSFilenameToURL(filename);
    if (n.loaded(url, undefined) !== undefined) {
      return;
    }
    const requests = n.giveModule(filename, url, source, typescript);
    try {
      walk(filename, url, requests, n.setType, n.answer);
    } catch (error) {
      n.forget(filename);
      throw error;
    }
  }

  function metaResolve(referrer, specifier) {
    try {
      return resolveSync({}, n.urlOf(referrer), specifier, { __proto__: null }).url;
    } catch (error) {
      switch (error?.code) {
        case 'ERR_UNSUPPORTED_DIR_IMPORT':
        case 'ERR_MODULE_NOT_FOUND': {
          const { url } = error;
          if (url) {
            return url;
          }
        }
      }
      throw error;
    }
  }

  // What the hooks gave for the CommonJS module `name`, once: its module runs once, and a later
  // `import` of the file with another query is not this one.
  function translated(name) {
    const known = commonjs.get(name);
    commonjs.delete(name);
    return known;
  }

  return {
    conversionOf,
    convertCJSFilenameToURL,
    convertURLToCJSFilename,
    link,
    linkRequired,
    loadHooks,
    loadWithHooks,
    metaResolve,
    registerHooks,
    resolveHooks,
    resolveWithHooks,
    translated,
    validateLoadStrict,
  };
})
