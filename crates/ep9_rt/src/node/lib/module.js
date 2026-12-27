// Ported for ep9 from Node.js lib/internal/modules/cjs/loader.js, lib/internal/modules/helpers.js,
// lib/internal/source_map/source_map_cache.js and lib/internal/modules/run_main.js. Read from the
// sources in the node v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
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
// The class Module: node's loader of CommonJS modules, step by step, for a program that changes a step
// (replaces Module._load, adds an entry to Module._extensions, registers hooks). A program that changes
// nothing keeps the loader in Rust (`module/cjs.rs`): each `require` asks `enter`, which gives itself
// then. Both ways use one cache, one prototype and one set of module objects.
//
// ep9 changes: no primordials, no debug log, no watch mode, no package map, no permission model and no
// --preserve-symlinks; no warning proxy as the prototype of the exports in a cycle; the caches of stat
// and realpath are not here. The resolution of `exports` and `imports` is in module_resolve.js, the
// hooks are in module_hooks.js, the class SourceMap is in source_map.js: each loads at its first use.
//
// The completion value is a function (n) -> { Module, and the functions of `Hook` in module/class.rs }.
(function (n) {
  'use strict';

  const {
    codes: { ERR_INVALID_ARG_TYPE, ERR_INVALID_ARG_VALUE },
    kEmptyObject,
    makeNodeErrorWithCode,
    validateObject,
    validateString,
  } = n.errors();
  const path = n.load('node:path');
  // (At its first use: a program that only calls `createRequire` needs no `process`.)
  const lazyProcess = () => n.load('node:process');
  const isWindows = n.windows;

  const ERR_INVALID_MODULE_SPECIFIER = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_MODULE_SPECIFIER',
    (request, reason, base) => `Invalid module "${request}" ${reason}${base ? ` imported from ${base}` : ''}`);
  const ERR_UNKNOWN_BUILTIN_MODULE = makeNodeErrorWithCode(Error, 'ERR_UNKNOWN_BUILTIN_MODULE',
    (id) => `No such built-in module: ${id}`);
  const ERR_UNKNOWN_MODULE_FORMAT = makeNodeErrorWithCode(RangeError, 'ERR_UNKNOWN_MODULE_FORMAT',
    (format, url) => `Unknown module format: ${format} for URL ${url}`);
  const ERR_METHOD_NOT_IMPLEMENTED = makeNodeErrorWithCode(Error, 'ERR_METHOD_NOT_IMPLEMENTED',
    (name) => `The ${name} method is not implemented`);

  // What the loader in Rust made before this file ran: the prototype of the modules, the cache, the
  // extensions with their handlers, the keys that node uses, and the parents (a WeakMap).
  const { prototype, cache, extensions, parents, keys } = n.loader();
  const [kIsMainSymbol, kIsCachedByESMLoader, kURL, kFormat, kIsExecuting] = keys;
  // The fields that node keeps under private symbols: { lastParent, source, exported, visited }.
  const fields = new WeakMap();
  const fieldsOf = (module) => {
    let f = fields.get(module);
    if (f === undefined) {
      f = { lastParent: undefined, source: undefined, exported: undefined, visited: false };
      fields.set(module, f);
    }
    return f;
  };

  const relativeResolveCache = { __proto__: null };
  let isPreloading = false;

  function setOwnProperty(target, property, value) {
    return Object.defineProperty(target, property, {
      __proto__: null,
      configurable: true,
      enumerable: true,
      value,
      writable: true,
    });
  }

  function emitExperimentalWarning(feature) {
    lazyProcess().emitWarning(
      `${feature} is an experimental feature and might change at any time`, 'ExperimentalWarning');
  }

  // ---- the built-in modules (lib/internal/bootstrap/realm.js) ----------------------------------------

  const builtinModules = Object.freeze(n.builtinModules());
  const schemeOnly = new Set();
  const withoutScheme = new Set();
  for (const id of builtinModules) {
    if (id.startsWith('node:')) {
      schemeOnly.add(id.slice(5));
    } else {
      withoutScheme.add(id);
    }
  }
  const canBeRequiredWithoutScheme = (id) => withoutScheme.has(id);
  const canBeRequiredByUsers = (id) => withoutScheme.has(id) || schemeOnly.has(id);

  function normalizeRequirableId(id) {
    if (id.startsWith('node:')) {
      const normalizedId = id.slice(5);
      if (canBeRequiredByUsers(normalizedId)) {
        return normalizedId;
      }
    } else if (withoutScheme.has(id)) {
      return id;
    }
    return undefined;
  }

  function isBuiltin(id) {
    return typeof id === 'string' && normalizeRequirableId(id) !== undefined;
  }

  // ---- the parts that load late ----------------------------------------------------------------------

  let resolver;
  const lazyResolve = () => (resolver ??= n.part('resolve')(n, internal));
  // The hooks of registerHooks: none before its first call.
  let hooks;
  const lazyHooks = () => (hooks ??= n.part('hooks')(n, internal));
  const hasResolveHooks = () => hooks !== undefined && hooks.resolveHooks.length !== 0;
  const hasLoadHooks = () => hooks !== undefined && hooks.loadHooks.length !== 0;

  // ---- the class -------------------------------------------------------------------------------------

  let _stat = function stat(filename) {
    return n.stat(filename);
  };

  // (A program can put another object there.)
  const { includes, push } = Array.prototype;

  function updateChildren(parent, child, scan) {
    const children = parent?.children;
    if (children && !(scan && includes.call(children, child))) {
      push.call(children, child);
    }
  }

  function Module(id = '', parent) {
    this.id = id;
    this.path = path.dirname(id);
    setOwnProperty(this, 'exports', {});
    parents.set(this, parent);
    if (parent) {
      fieldsOf(this).lastParent = parent;
    }
    updateChildren(parent, this, false);
    this.filename = null;
    this.loaded = false;
    this.children = [];
  }
  Module.prototype = prototype;

  Object.defineProperty(Module, '_stat', {
    __proto__: null,
    get() { return _stat; },
    set(stat) {
      emitExperimentalWarning('Module._stat');
      _stat = stat;
      return true;
    },
    configurable: true,
  });

  Module._cache = cache;
  Module._pathCache = { __proto__: null };
  Module._extensions = extensions;
  let modulePaths = [];
  Module.globalPaths = [];

  // Is the text around a module changed?
  let patched = false;

  let wrap = function (script) {
    return Module.wrapper[0] + script + Module.wrapper[1];
  };

  const wrapper = [
    '(function (exports, require, module, __filename, __dirname) { ',
    '\n});',
  ];

  let wrapperProxy = new Proxy(wrapper, {
    __proto__: null,

    set(target, property, value, receiver) {
      patched = true;
      return Reflect.set(target, property, value, receiver);
    },

    defineProperty(target, property, descriptor) {
      patched = true;
      return Object.defineProperty(target, property, descriptor);
    },
  });

  Object.defineProperty(Module, 'wrap', {
    __proto__: null,
    get() {
      return wrap;
    },

    set(value) {
      patched = true;
      wrap = value;
    },
  });

  Object.defineProperty(Module, 'wrapper', {
    __proto__: null,
    get() {
      return wrapperProxy;
    },

    set(value) {
      patched = true;
      wrapperProxy = value;
    },
  });

  Object.defineProperty(prototype, 'constructor', {
    __proto__: null,
    get: function () {
      return Module;
    },
    set: undefined,
    configurable: false,
    enumerable: false,
  });

  Object.defineProperty(prototype, 'isPreloading', {
    __proto__: null,
    get() { return isPreloading; },
    set: undefined,
    configurable: false,
    enumerable: false,
  });

  // node: util.deprecate with a warning only under --pending-deprecation.
  Object.defineProperty(prototype, 'parent', {
    __proto__: null,
    get: { deprecated() { return parents.get(this); } }.deprecated,
    set: { deprecated(value) { parents.set(this, value); } }.deprecated,
    configurable: false,
    enumerable: false,
  });
  // The debug log of node: it writes only under NODE_DEBUG=module.
  Module._debug = function deprecated() {};
  Module.isBuiltin = isBuiltin;

  // ---- the search for a file --------------------------------------------------------------------------

  let _readPackage = function (requestPath) {
    return lazyResolve().read(path.resolve(requestPath, 'package.json'));
  };
  Object.defineProperty(Module, '_readPackage', {
    __proto__: null,
    get() { return _readPackage; },
    set(readPackage) {
      emitExperimentalWarning('Module._readPackage');
      _readPackage = readPackage;
      return true;
    },
    configurable: true,
  });

  function tryPackage(requestPath, exts, isMain, originalPath) {
    const { main: pkg, pjsonPath } = _readPackage(requestPath);

    if (!pkg) {
      return tryExtensions(path.resolve(requestPath, 'index'), exts, isMain);
    }

    const filename = path.resolve(requestPath, pkg);
    let actual = tryFile(filename, isMain) ||
      tryExtensions(filename, exts, isMain) ||
      tryExtensions(path.resolve(filename, 'index'), exts, isMain);
    if (actual === false) {
      actual = tryExtensions(path.resolve(requestPath, 'index'), exts, isMain);
      if (!actual) {
        const err = new Error(
          `Cannot find module '${filename}'. ` +
          'Please verify that the package.json has a valid "main" entry',
        );
        err.code = 'MODULE_NOT_FOUND';
        err.path = pjsonPath;
        err.requestPath = originalPath;
        throw err;
      } else {
        lazyProcess().emitWarning(
          `Invalid 'main' field in '${pjsonPath}' of '${pkg}'. ` +
            'Please either fix that or report it to the module author',
          'DeprecationWarning',
          'DEP0128',
        );
      }
    }
    return actual;
  }

  function tryFile(requestPath, isMain) {
    const rc = _stat(requestPath);
    if (rc !== 0) { return; }
    return n.realpath(requestPath);
  }

  function tryExtensions(basePath, exts, isMain) {
    for (let i = 0; i < exts.length; i++) {
      const filename = tryFile(basePath + exts[i], isMain);

      if (filename) {
        return filename;
      }
    }
    return false;
  }

  function findLongestRegisteredExtension(filename) {
    const name = path.basename(filename);
    let currentExtension;
    let index;
    let startIndex = 0;
    while ((index = name.indexOf('.', startIndex)) !== -1) {
      startIndex = index + 1;
      if (index === 0) { continue; } // Skip dotfiles like .gitignore
      currentExtension = name.slice(index);
      if (Module._extensions[currentExtension]) { return currentExtension; }
    }
    return '.js';
  }

  function trySelfParentPath(parent) {
    if (!parent) { return false; }

    if (parent.filename) {
      return parent.filename;
    } else if (parent.id === '<repl>' || parent.id === 'internal/preload') {
      try {
        return lazyProcess().cwd() + path.sep;
      } catch {
        return false;
      }
    }
  }

  function trySelf(parentPath, request, conditions) {
    if (!parentPath) { return false; }

    const pkg = lazyResolve().getNearestParentPackageJSON(parentPath);
    if (pkg?.data.exports === undefined || pkg.data.name === undefined) {
      return false;
    }

    let expansion;
    if (request === pkg.data.name) {
      expansion = '.';
    } else if (request.startsWith(`${pkg.data.name}/`)) {
      expansion = '.' + request.slice(pkg.data.name.length);
    } else {
      return false;
    }

    const pkgPath = path.dirname(pkg.path);
    const { pathToFileURL } = n.load('node:url');
    try {
      return finalizeEsmResolution(lazyResolve().packageExportsResolve(
        pathToFileURL(pkg.path), expansion, pkg.data,
        pathToFileURL(parentPath), conditions), parentPath, pkgPath);
    } catch (e) {
      if (e.code === 'ERR_MODULE_NOT_FOUND') {
        throw createEsmNotFoundErr(expansion, pkgPath);
      }
      throw e;
    }
  }

  // This only applies to requests of a specific form:
  // 1. `name/.*`
  // 2. `@scope/name/.*`
  const EXPORTS_PATTERN = /^((?:@[^/\\%]+\/)?[^./\\%][^/\\%]*)(\/.*)?$/;

  function resolveExports(nmPath, request, conditions) {
    // The implementation's behavior is meant to mirror resolution in ESM.
    const { 1: name, 2: expansion = '' } = EXPORTS_PATTERN.exec(request) || kEmptyObject;
    if (!name) { return; }
    const pkgPath = path.resolve(nmPath, name);
    const pkg = _readPackage(pkgPath);
    if (pkg.exists && pkg.exports != null) {
      const { pathToFileURL } = n.load('node:url');
      try {
        return finalizeEsmResolution(lazyResolve().packageExportsResolve(
          pathToFileURL(pkgPath + '/package.json'), '.' + expansion, pkg, null,
          conditions), null, pkgPath);
      } catch (e) {
        if (e.code === 'ERR_MODULE_NOT_FOUND') {
          throw createEsmNotFoundErr(request, pkgPath + '/package.json');
        }
        throw e;
      }
    }
  }

  // The conditions of `require` (node has 'node-addons' too: ep9 loads no addon).
  const cjsConditionsArray = Object.freeze(['require', 'node', 'module-sync']);
  const cjsConditions = new Set(cjsConditionsArray);

  Module._findPath = function (request, paths, isMain, conditions = cjsConditions) {
    const absoluteRequest = path.isAbsolute(request);
    if (absoluteRequest) {
      paths = [''];
    } else if (!paths || paths.length === 0) {
      return false;
    }

    const cacheKey = request + '\x00' + paths.join('\x00');
    const entry = Module._pathCache[cacheKey];
    if (entry) {
      return entry;
    }

    let exts;
    const trailingSlash = request.length > 0 &&
      (request.endsWith('/') || (
        request.endsWith('.') &&
        (
          request.length === 1 ||
          request[request.length - 2] === '/' ||
          (request[request.length - 2] === '.' && (
            request.length === 2 ||
            request[request.length - 3] === '/'
          ))
        )
      ));

    let insidePath = true;
    if (isRelative(request)) {
      const normalizedRequest = path.normalize(request);
      if (normalizedRequest.startsWith('..')) {
        insidePath = false;
      }
    }

    // For each path
    for (let i = 0; i < paths.length; i++) {
      // Don't search further if path doesn't exist
      const curPath = paths[i];
      if (typeof curPath !== 'string') {
        throw new ERR_INVALID_ARG_TYPE('paths', 'array of strings', paths);
      }
      if (insidePath && curPath && _stat(curPath) < 1) {
        continue;
      }

      if (!absoluteRequest) {
        const exportsResolved = resolveExports(curPath, request, conditions);
        if (exportsResolved) {
          return exportsResolved;
        }
      }

      const basePath = path.resolve(curPath, request);
      let filename;

      const rc = _stat(basePath);
      if (!trailingSlash) {
        if (rc === 0) {  // File.
          filename = n.realpath(basePath);
        }

        if (!filename) {
          // Try it with each of the extensions
          exts ??= Object.keys(Module._extensions);
          filename = tryExtensions(basePath, exts, isMain);
        }
      }

      if (!filename && rc === 1) {  // Directory.
        // try it with each of the extensions at "index"
        exts ??= Object.keys(Module._extensions);
        filename = tryPackage(basePath, exts, isMain, request);
      }

      if (filename) {
        Module._pathCache[cacheKey] = filename;
        return filename;
      }
    }

    return false;
  };

  Module._nodeModulePaths = function (from) {
    // Guarantee that 'from' is absolute.
    return n.nodeModulePaths(path.resolve(from));
  };

  Module._resolveLookupPaths = function (request, parent) {
    if (normalizeRequirableId(request)) {
      return null;
    }

    // Check for node modules paths.
    if (request[0] !== '.' ||
        (request.length > 1 &&
        request[1] !== '.' &&
        request[1] !== '/' &&
        (!isWindows || request[1] !== '\\'))) {
      const paths = parent?.paths?.length ? [...parent.paths, ...modulePaths] : modulePaths;
      return paths.length > 0 ? paths : null;
    }

    // In REPL, parent.filename is null.
    if (!parent || !parent.id || !parent.filename) {
      // Make require('./path/to/foo') work - normally the path is taken
      // from realpath(__filename) but in REPL there is no filename
      return ['.'];
    }

    return [path.dirname(parent.filename)];
  };

  // ---- the cache and the load --------------------------------------------------------------------------

  function getExportsForCircularRequire(module) {
    n.checkCycle(module, fields.get(module)?.lastParent);
    return module.exports;
  }

  function wrapResolveFilename(specifier, parent, isMain, options) {
    const filename = Module._resolveFilename(specifier, parent, isMain, options).toString();
    return { __proto__: null, url: undefined, format: undefined, filename };
  }

  function defaultResolveImplForCJSLoading(specifier, parent, isMain, options) {
    // For backwards compatibility, when encountering requests starting with node:,
    // throw ERR_UNKNOWN_BUILTIN_MODULE on failure or return the normalized ID on success
    // without going into Module._resolveFilename.
    if (specifier.startsWith('node:')) {
      const normalized = normalizeRequirableId(specifier);
      if (!normalized) {
        throw new ERR_UNKNOWN_BUILTIN_MODULE(specifier);
      }
      return { __proto__: null, url: specifier, format: 'builtin', filename: normalized };
    }
    return wrapResolveFilename(specifier, parent, isMain, options);
  }

  function resolveForCJSWithHooks(specifier, parent, isMain, internalOptions) {
    const { requireResolveOptions, shouldSkipModuleHooks } = internalOptions;
    const defaultResolveImpl = requireResolveOptions ?
      wrapResolveFilename : defaultResolveImplForCJSLoading;
    // Fast path: no hooks, just return simple results.
    if (!hasResolveHooks() || shouldSkipModuleHooks) {
      return defaultResolveImpl(specifier, parent, isMain, requireResolveOptions);
    }

    // Slow path: has hooks, do the URL conversions and invoke hooks with contexts.
    const { conversionOf, convertCJSFilenameToURL, convertURLToCJSFilename, resolveWithHooks } = hooks;
    let known;
    let parentURL;
    if (parent) {
      if (!parent[kURL] && parent.filename) {
        parent[kURL] = convertCJSFilenameToURL(parent.filename);
      }
      parentURL = parent[kURL];
    }

    // This is used as the last nextResolve for the resolve hooks.
    function defaultResolve(specifier, context) {
      // In the hooks, context.conditions is passed around as an array, but internally
      // the resolution helpers expect a Set. Do the conversion here.
      let conditionSet;
      const conditions = context.conditions;
      if (conditions !== undefined && conditions !== cjsConditionsArray) {
        if (!Array.isArray(conditions)) {
          throw new ERR_INVALID_ARG_VALUE('context.conditions', conditions, 'expected an array');
        }
        conditionSet = new Set(conditions);
      } else {
        conditionSet = cjsConditions;
      }

      const result = defaultResolveImpl(specifier, parent, isMain, {
        __proto__: null,
        paths: requireResolveOptions?.paths,
        conditions: conditionSet,
      });
      // If the default resolver does not return a URL, convert it for the public API.
      if (result.url === undefined) {
        known = conversionOf(result.filename);
        result.url = known.url;
      }

      // Remove filename because it's not part of the public API.
      return { __proto__: null, url: result.url, format: result.format };
    }

    const resolveResult = resolveWithHooks(specifier, parentURL, /* importAttributes */ undefined,
                                           cjsConditionsArray, defaultResolve);
    const { url, format } = resolveResult;
    // Convert the URL from the hook chain back to a filename for internal use.
    const filename = url === known?.url ?
      (known.filename ??= convertURLToCJSFilename(url)) : convertURLToCJSFilename(url);
    return { __proto__: null, url, format, filename, parentURL };
  }

  function defaultLoadImpl(filename, format) {
    switch (format) {
      case undefined:
      case null:
      case 'module':
      case 'commonjs':
      case 'json':
      case 'module-typescript':
      case 'commonjs-typescript':
      case 'typescript': {
        return n.load('node:fs').readFileSync(filename, 'utf8');
      }
      case 'builtin':
        return null;
      default:
        // URL is not necessarily necessary/available - convert it on the spot for errors.
        throw new ERR_UNKNOWN_MODULE_FORMAT(format, lazyHooks().convertCJSFilenameToURL(filename));
    }
  }

  function getDefaultLoad(url, filename) {
    return function defaultLoad(urlFromHook, context) {
      // If the url is the same as the original one, save the conversion.
      const isLoadingOriginalModule = (urlFromHook === url);
      const filenameFromHook = isLoadingOriginalModule ? filename : hooks.convertURLToCJSFilename(urlFromHook);
      const source = defaultLoadImpl(filenameFromHook, context.format);
      // Format from context is directly returned, because format detection should only be
      // done after the entire load chain is completed.
      return { source, format: context.format };
    };
  }

  function loadBuiltinWithHooks(id, url, format) {
    let resultFromHook;
    if (hasLoadHooks()) {
      url ??= `node:${id}`;
      resultFromHook = hooks.loadWithHooks(url, format || 'builtin', /* importAttributes */ undefined,
                                           cjsConditionsArray, getDefaultLoad(url, id), hooks.validateLoadStrict);
      if (resultFromHook.format && resultFromHook.format !== 'builtin') {
        // Format has been overridden, return result for the caller to continue loading.
        return { builtinExports: undefined, resultFromHook };
      }
    }

    // No hooks or the hooks have not overridden the format. Load it as a builtin module and return the
    // exports.
    return { builtinExports: n.load(`node:${id}`), resultFromHook: undefined };
  }

  Module._load = function (request, parent, isMain, internalOptions = kEmptyObject) {
    let relResolveCacheIdentifier;
    if (parent) {
      // Fast path for (lazy loaded) modules in the same directory. The indirect
      // caching is required to allow cache invalidation without changing the old
      // cache key names.
      relResolveCacheIdentifier = `${parent.path}\x00${request}`;
      const filename = relativeResolveCache[relResolveCacheIdentifier] ??
        // What a `require` of the loader in Rust found.
        n.found(`${parent.path}`, `${request}`);
      if (filename !== undefined) {
        const cachedModule = Module._cache[filename];
        if (cachedModule !== undefined) {
          updateChildren(parent, cachedModule, true);
          if (!cachedModule.loaded) {
            return getExportsForCircularRequire(cachedModule);
          }
          return cachedModule.exports;
        }
        delete relativeResolveCache[relResolveCacheIdentifier];
      }
    }

    // If the module has been resolved by a short-circuiting synchronous resolve hook,
    // avoid running the default resolution from disk again.
    const resolveResult = internalOptions.resolved ??
      resolveForCJSWithHooks(request, parent, isMain, internalOptions);
    let { format } = resolveResult;
    const { url, filename } = resolveResult;

    let resultFromLoadHook;
    // For backwards compatibility, if the request itself starts with node:, load it before checking
    // Module._cache. Otherwise, load it after the check.
    if (request === url && request.startsWith('node:')) {
      const normalized = normalizeRequirableId(request);
      if (normalized) {  // It's a builtin module.
        const { resultFromHook, builtinExports } = loadBuiltinWithHooks(normalized, url, format);
        if (builtinExports) {
          return builtinExports;
        }
        // The format of the builtin has been overridden by user hooks. Continue loading.
        resultFromLoadHook = resultFromHook;
        format = resultFromLoadHook.format;
      }
    }

    // If load hooks overrides the format for a built-in, bypass the cache.
    let cachedModule;
    if (resultFromLoadHook === undefined) {
      cachedModule = Module._cache[filename];
      if (cachedModule !== undefined) {
        updateChildren(parent, cachedModule, true);
        if (cachedModule.loaded) {
          return cachedModule.exports;
        }
        // If it's not cached by the ESM loader, the loading request
        // comes from required CJS, and we can consider it a circular
        // dependency when it's cached.
        if (!cachedModule[kIsCachedByESMLoader]) {
          return getExportsForCircularRequire(cachedModule);
        }
        // If it's cached by the ESM loader as a way to indirectly pass
        // the module in to avoid creating it twice, the loading request
        // came from imported CJS. In that case use the mark
        // to determine if it's loading or not.
        const own = fieldsOf(cachedModule);
        if (own.visited || cachedModule[kIsExecuting]) {
          return getExportsForCircularRequire(cachedModule);
        }
        // This is an ESM loader created cache entry, mark it as visited and fallthrough to loading the module.
        own.visited = true;
      }
    }

    if (resultFromLoadHook === undefined && canBeRequiredWithoutScheme(filename)) {
      const { resultFromHook, builtinExports } = loadBuiltinWithHooks(filename, url, format);
      if (builtinExports) {
        return builtinExports;
      }
      // The format of the builtin has been overridden by user hooks. Continue loading.
      resultFromLoadHook = resultFromHook;
      format = resultFromLoadHook.format;
    }

    // Don't call updateChildren(), Module constructor already does.
    const module = cachedModule || new Module(filename, parent);

    if (!cachedModule) {
      if (isMain) {
        n.setMain(module);
        module.id = '.';
        module[kIsMainSymbol] = true;
      } else {
        module[kIsMainSymbol] = false;
      }
      if (resultFromLoadHook !== undefined) {
        fieldsOf(module).source = resultFromLoadHook.source;
      }

      Module._cache[filename] = module;
      module[kIsCachedByESMLoader] = false;
      // If there are resolve hooks, carry the context information into the
      // load hooks for the module keyed by the (potentially customized) filename.
      module[kURL] = url;
      module[kFormat] = format;
    } else {
      fieldsOf(module).lastParent = parent;
    }

    // The module source was provided by a short-circuiting synchronous hook,
    // assign them into the module to avoid triggering the default load step again.
    if (internalOptions.source !== undefined) {
      fieldsOf(module).source ??= internalOptions.source;
      module[kURL] ??= url;
      module[kFormat] ??= format;
    }

    if (parent !== undefined) {
      relativeResolveCache[relResolveCacheIdentifier] = filename;
    }

    let threw = true;
    try {
      module.load(filename);
      threw = false;
    } finally {
      if (threw) {
        delete Module._cache[filename];
        if (parent !== undefined) {
          delete relativeResolveCache[relResolveCacheIdentifier];
          const children = parent?.children;
          if (Array.isArray(children)) {
            const index = children.indexOf(module);
            if (index !== -1) {
              children.splice(index, 1);
            }
          }
        }
      }
    }

    return module.exports;
  };

  Module._resolveFilename = function (request, parent, isMain, options) {
    if (normalizeRequirableId(request)) {
      return request;
    }
    const conditions = (options?.conditions) || cjsConditions;

    let paths;

    if (typeof options === 'object' && options !== null) {
      if (Array.isArray(options.paths)) {
        if (isRelative(request)) {
          paths = options.paths;
        } else {
          const fakeParent = new Module('', null);

          paths = [];

          for (let i = 0; i < options.paths.length; i++) {
            const path = options.paths[i];
            fakeParent.paths = Module._nodeModulePaths(path);
            const lookupPaths = Module._resolveLookupPaths(request, fakeParent);

            for (let j = 0; j < lookupPaths.length; j++) {
              if (!paths.includes(lookupPaths[j])) {
                paths.push(lookupPaths[j]);
              }
            }
          }
        }
      } else if (options.paths === undefined) {
        paths = Module._resolveLookupPaths(request, parent);
      } else {
        throw new ERR_INVALID_ARG_VALUE('options.paths', options.paths);
      }
    } else {
      paths = Module._resolveLookupPaths(request, parent);
    }

    const parentPath = trySelfParentPath(parent);

    if (request[0] === '#' && (parent.filename || parent.id === '<repl>')) {
      const pkg = lazyResolve().getNearestParentPackageJSON(parentPath);
      if (pkg?.data.imports != null) {
        const { pathToFileURL } = n.load('node:url');
        try {
          return finalizeEsmResolution(
            lazyResolve().packageImportsResolve(request, pathToFileURL(parentPath), conditions),
            parentPath,
            pkg.path,
          );
        } catch (e) {
          if (e.code === 'ERR_MODULE_NOT_FOUND') {
            throw createEsmNotFoundErr(request);
          }
          throw e;
        }
      }
    }

    // Try module self resolution first
    const selfResolved = trySelf(parentPath, request, conditions);
    if (selfResolved) {
      const cacheKey = request + '\x00' + (paths.length === 1 ? paths[0] : paths.join('\x00'));
      Module._pathCache[cacheKey] = selfResolved;
      return selfResolved;
    }

    // Look up the filename first, since that's the cache key.
    const filename = Module._findPath(request, paths, isMain, conditions);
    if (filename) { return filename; }

    const requireStack = getRequireStack(parent);
    let message = `Cannot find module '${request}'`;
    if (requireStack.length > 0) {
      message = message + '\nRequire stack:\n- ' + requireStack.join('\n- ');
    }
    const err = new Error(message);
    setOwnProperty(err, 'code', 'MODULE_NOT_FOUND');
    setOwnProperty(err, 'requireStack', requireStack);

    throw err;
  };

  function getRequireStack(parent) {
    const requireStack = [];
    for (let cursor = parent; cursor; cursor = parents.get(cursor)) {
      requireStack.push(cursor.filename || cursor.id);
    }
    return requireStack;
  }

  const encodedSepRegEx = /%2F|%5C/i;

  function finalizeEsmResolution(resolved, parentPath, pkgPath) {
    if (encodedSepRegEx.exec(resolved) !== null) {
      throw new ERR_INVALID_MODULE_SPECIFIER(
        resolved, 'must not include encoded "/" or "\\" characters', parentPath);
    }
    const filename = n.load('node:url').fileURLToPath(resolved);
    const actual = tryFile(filename);
    if (actual) {
      return actual;
    }
    throw createEsmNotFoundErr(filename, pkgPath);
  }

  function createEsmNotFoundErr(request, path) {
    const err = new Error(`Cannot find module '${request}'`);
    err.code = 'MODULE_NOT_FOUND';
    if (path) {
      err.path = path;
    }
    return err;
  }

  function getExtensionForFormat(format) {
    switch (format) {
      case 'addon':
        return '.node';
      case 'json':
        return '.json';
      default:
        return '.js';
    }
  }

  // ---- the methods of a module -------------------------------------------------------------------------

  // The 3 methods replace the lazy accessors that the loader in Rust put on the prototype.
  setOwnProperty(prototype, 'load', function (filename) {
    if (this.loaded) {
      throw new (makeNodeErrorWithCode(Error, 'ERR_INTERNAL_ASSERTION', (id) => `The module ${id} is loaded`))(this.id);
    }
    this.filename ??= filename;
    this.paths ??= Module._nodeModulePaths(path.dirname(filename));

    // If the format is already overridden by hooks, convert that back to extension.
    let extension;
    if (this[kFormat] !== undefined) {
      extension = getExtensionForFormat(this[kFormat]);
    } else {
      extension = findLongestRegisteredExtension(filename);
    }

    Module._extensions[extension](this, filename);
    this.loaded = true;

    // Create module entry at load time to snapshot exports correctly
    const exports = this.exports;
    // Preemptively cache for ESM loader.
    fieldsOf(this).exported = exports;
  });

  setOwnProperty(prototype, 'require', function (id) {
    validateString(id, 'id');
    if (id === '') {
      throw new ERR_INVALID_ARG_VALUE('id', id, 'must be a non-empty string');
    }
    // The label of the trace (`wrapModuleLoad`) comes first: a RangeError for a request at the longest string.
    if (id.length > 2 ** 28) void `[${this.id}] [${id}]`;
    return Module._load(id, this, /* isMain */ false);
  });

  function loadESMFromCJS(mod, filename, source, typescript) {
    if (mod[kIsMainSymbol]) {
      n.setMain(undefined);
      import(n.load('node:url').pathToFileURL(filename).href);
      return;
    }
    const parent = fields.get(mod)?.lastParent;
    if (hooks !== undefined && (hasResolveHooks() || hasLoadHooks())) {
      hooks.linkRequired(filename, source, typescript);
    }
    n.requireESM(mod, filename, source, typescript, parent?.filename);
  }

  setOwnProperty(prototype, '_compile', function (content, filename, format) {
    const typescript = format === 'commonjs-typescript' || format === 'module-typescript' || format === 'typescript';
    if (typescript && /[\\/]node_modules[\\/]/.test(filename)) {
      throw new (makeNodeErrorWithCode(Error, 'ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING',
        (file) => `Stripping types is currently unsupported for files under node_modules, for "${file}"`,
      ))(lazyHooks().convertCJSFilenameToURL(filename));
    }

    if (format !== 'module' && format !== 'module-typescript') {
      // The function, or undefined for a text that is an ES module. A text of a known format is
      // not tried as one.
      const detect = format === undefined || format === null || format === 'typescript';
      const compiledWrapper = patched ?
        n.runWrapped(`${Module.wrap(content)}`, filename) :
        n.compile(`${content}`, filename, typescript, detect);
      if (compiledWrapper !== undefined) {
        const dirname = path.dirname(filename);
        const require = makeRequireFunction(this, filename);
        const exports = this.exports;
        this[kIsExecuting] = true;
        const parent = fields.get(this)?.lastParent;
        n.starts(filename, parent?.filename);
        let result;
        try {
          result = Reflect.apply(compiledWrapper, exports, [exports, require, this, filename, dirname]);
        } finally {
          n.ends(filename);
        }
        this[kIsExecuting] = false;
        return result;
      }
    }
    loadESMFromCJS(this, filename, `${content}`, typescript);
  });

  function loadSource(mod, filename, formatFromNode) {
    if (mod[kFormat] === undefined) {
      mod[kFormat] = formatFromNode;
    }
    const own = fieldsOf(mod);
    // If the module was loaded before, just return.
    if (own.source !== undefined) {
      return { source: own.source, format: mod[kFormat] };
    }

    // Fast path: no hooks, just load it and return.
    if (!hasLoadHooks()) {
      const source = defaultLoadImpl(filename, formatFromNode);
      return { source, format: formatFromNode };
    }

    if (mod[kURL] === undefined) {
      mod[kURL] = hooks.convertCJSFilenameToURL(filename);
    }

    const defaultLoad = getDefaultLoad(mod[kURL], filename);
    const loadResult = hooks.loadWithHooks(mod[kURL], mod[kFormat], /* importAttributes */ undefined,
                                           cjsConditionsArray, defaultLoad, hooks.validateLoadStrict);
    // Reset the module properties with load hook results.
    if (loadResult.format !== undefined) {
      mod[kFormat] = loadResult.format;
    }
    own.source = loadResult.source;
    return { source: own.source, format: mod[kFormat] };
  }

  const packageType = (filename) => lazyResolve().getNearestParentPackageJSON(filename)?.data.type;

  // What the 3 functions of Module._extensions do.
  function loadJS(module, filename) {
    let format;
    if (filename.endsWith('.cjs')) {
      format = 'commonjs';
    } else if (filename.endsWith('.mjs')) {
      format = 'module';
    } else if (filename.endsWith('.js')) {
      const typeFromPjson = packageType(filename);
      if (typeFromPjson === 'module' || typeFromPjson === 'commonjs' || !typeFromPjson) {
        format = typeFromPjson;
      }
    } else if (filename.endsWith('.mts')) {
      format = 'module-typescript';
    } else if (filename.endsWith('.cts')) {
      format = 'commonjs-typescript';
    } else if (filename.endsWith('.ts')) {
      const typeFromPjson = packageType(filename);
      if (typeFromPjson === 'module') {
        format = 'module-typescript';
      } else if (typeFromPjson === 'commonjs') {
        format = 'commonjs-typescript';
      } else {
        format = 'typescript';
      }
    }
    const { source, format: loadedFormat } = loadSource(module, filename, format);
    module._compile(source, filename, loadedFormat);
  }

  function loadJSON(module, filename) {
    const { source: content } = loadSource(module, filename, 'json');

    try {
      setOwnProperty(module, 'exports', JSON.parse(content.charCodeAt(0) === 0xFEFF ? content.slice(1) : content));
    } catch (err) {
      err.message = filename + ': ' + err.message;
      throw err;
    }
  }

  function loadAddon(module, filename) {
    // Node-API is a later milestone: `process.dlopen` throws, or is not there.
    const process = lazyProcess();
    if (typeof process.dlopen !== 'function') {
      throw new ERR_METHOD_NOT_IMPLEMENTED('process.dlopen()');
    }
    return process.dlopen(module, path.toNamespacedPath(filename));
  }

  // ---- require functions -------------------------------------------------------------------------------

  // `require`, `require.resolve` and their properties, made in Rust as for every other module.
  const makeRequireFunction = (mod, filename) => n.makeRequire(mod, filename);

  function createRequireFromPath(filename, fileURL) {
    // Allow a directory to be passed as the filename
    const trailingSlash = filename.endsWith('/') || (isWindows && filename.endsWith('\\'));

    const proxyPath = trailingSlash ? path.join(filename, 'noop.js') : filename;

    const m = new Module(proxyPath);
    m.filename = proxyPath;
    if (fileURL !== undefined) {
      // Save the URL if createRequire() was given a URL, to preserve search params, if any.
      m[kURL] = fileURL.href;
    }

    m.paths = Module._nodeModulePaths(m.path);
    return makeRequireFunction(m, proxyPath);
  }

  const createRequireError = 'must be a file URL object, file URL string, or ' +
    'absolute path string';

  // node's isURL (lib/internal/url.js).
  const isURL = (self) => Boolean(self?.href && self.protocol && self.auth === undefined && self.path === undefined);

  function createRequire(filenameOrURL) {
    if (typeof filenameOrURL === 'string' && Module._nodeModulePaths === _nodeModulePaths) {
      // The steps below, in Rust: for a path or a URL that has one form only.
      const require = n.createRequire(filenameOrURL);
      if (require !== undefined) {
        return require;
      }
    }
    let filepath, fileURL;

    if (isURL(filenameOrURL) ||
        (typeof filenameOrURL === 'string' && !path.isAbsolute(filenameOrURL))) {
      const { fileURLToPath, URL } = n.load('node:url');
      try {
        // It might be an URL, try to convert it.
        // If it's a relative path, it would not parse and would be considered invalid per
        // the documented contract.
        fileURL = new URL(filenameOrURL);
        filepath = fileURLToPath(fileURL);
      } catch {
        throw new ERR_INVALID_ARG_VALUE('filename', filenameOrURL, createRequireError);
      }
    } else if (typeof filenameOrURL !== 'string') {
      throw new ERR_INVALID_ARG_VALUE('filename', filenameOrURL, createRequireError);
    } else {
      filepath = filenameOrURL;
    }
    return createRequireFromPath(filepath, fileURL);
  }

  function isRelative(path) {
    if (path[0] !== '.') { return false; }

    return path.length === 1 || path === '..' ||
      path.startsWith('./') ||
      path.startsWith('../') ||
      (isWindows && (path.startsWith('.\\') || path.startsWith('..\\')));
  }

  Module.createRequire = createRequire;

  function initPaths(homeDir, nodePath, execPath) {
    // process.execPath is $PREFIX/bin/node except on Windows where it is
    // $PREFIX\node.exe where $PREFIX is the root of the Node.js installation.
    const prefixDir = isWindows ?
      path.resolve(execPath, '..') :
      path.resolve(execPath, '..', '..');

    const paths = [path.resolve(prefixDir, 'lib', 'node')];

    if (homeDir) {
      paths.unshift(path.resolve(homeDir, '.node_libraries'));
      paths.unshift(path.resolve(homeDir, '.node_modules'));
    }

    if (nodePath) {
      paths.unshift(...nodePath.split(path.delimiter).filter(Boolean));
    }

    modulePaths = paths;

    // Clone as a shallow copy, for introspection.
    Module.globalPaths = modulePaths.slice();
  }

  Module._initPaths = function () {
    const { env, execPath } = lazyProcess();
    initPaths(isWindows ? env.USERPROFILE : env.HOME, env.NODE_PATH, execPath);
  };

  Module._preloadModules = function (requests) {
    if (!Array.isArray(requests)) { return; }

    isPreloading = true;

    // Preloaded modules have a dummy parent module which is deemed to exist
    // in the current working directory. This seeds the search path for
    // preloaded modules.
    const parent = new Module('internal/preload', null);
    try {
      parent.paths = Module._nodeModulePaths(lazyProcess().cwd());
    } catch (e) {
      if (e.code !== 'ENOENT') {
        isPreloading = false;
        throw e;
      }
    }
    for (let i = 0; i < requests.length; i++) {
      parent.require(requests[i]);
    }
    isPreloading = false;
  };

  Module.syncBuiltinESMExports = function syncBuiltinESMExports() {
    n.syncBuiltins();
  };

  Module.Module = Module;

  // ---- the rest of node:module -------------------------------------------------------------------------

  Module.registerHooks = function registerHooks(hooks) {
    return lazyHooks().registerHooks(hooks);
  };

  Module.builtinModules = builtinModules;

  Module.runMain = function executeUserEntryPoint(main = lazyProcess().argv[1]) {
    Module._load(path.resolve(main), null, true);
  };

  Module.register = function register(specifier, parentURL = undefined, options) {
    // Its hooks run on a thread of their own, while the program waits.
    throw new ERR_METHOD_NOT_IMPLEMENTED('module.register() (ep9 has module.registerHooks())');
  };

  const compileCacheStatus = Object.freeze({
    __proto__: null, FAILED: 0, ENABLED: 1, ALREADY_ENABLED: 2, DISABLED: 3,
  });
  Module.constants = Object.freeze({ __proto__: null, compileCacheStatus });

  // The code cache of the binary (load.rs), in the form of node's binding.
  function wrongType(message) {
    return Object.assign(new TypeError(message), { code: 'ERR_INVALID_ARG_TYPE' });
  }

  function enableCodeCache(directory) {
    if (typeof directory !== 'string') { throw wrongType('cacheDir should be a string'); }
    if (lazyProcess().env.NODE_DISABLE_COMPILE_CACHE !== undefined) {
      return [compileCacheStatus.DISABLED, 'Disabled by NODE_DISABLE_COMPILE_CACHE'];
    }
    return n.compileCache(path.resolve(directory));
  }

  Module.enableCompileCache = function enableCompileCache(options) {
    let directory;
    const { env } = lazyProcess();

    if (typeof options === 'object' && options !== null) {
      // (An entry of ep9 names no path, so each one is portable.)
      ({ directory } = options);
      void options.portable;
    } else {
      directory = options;
    }
    if (directory === undefined) {
      directory = env.NODE_COMPILE_CACHE || path.join(n.load('node:os').tmpdir(), 'node-compile-cache');
    }
    const [status, message, used] = enableCodeCache(directory);
    const result = { status };
    if (message) {
      result.message = message;
    }
    if (used) {
      result.directory = used;
    }
    return result;
  };

  Module.findPackageJSON = function findPackageJSON(specifier, base = 'data:') {
    return lazyResolve().findPackageJSON(arguments.length, specifier, base);
  };

  // (An arrow function: as the native function of node it has no `prototype`.)
  const flushCompileCache = (...options) => {
    if (options[0] !== undefined && typeof options[0] !== 'boolean') {
      throw wrongType('keepDeserializedCache should be a boolean');
    }
    n.compileCache(true);
  };
  Module.flushCompileCache = flushCompileCache;

  Module.getCompileCacheDir = function getCompileCacheDir() {
    return n.compileCache();
  };

  Module.stripTypeScriptTypes = function stripTypeScriptTypes(code, options = kEmptyObject) {
    throw new ERR_METHOD_NOT_IMPLEMENTED('module.stripTypeScriptTypes()');
  };

  let sourceMapsSupport = Object.freeze({
    __proto__: null,
    enabled: false,
    nodeModules: false,
    generatedCode: false,
  });

  Module.findSourceMap = function findSourceMap(sourceURL) {
    // The support is never on (setSourceMapsSupport): node gives undefined then.
    return undefined;
  };

  // The class of source_map.js, behind a class of the same form: a program that reads the exports of
  // this module does not load it.
  let RealSourceMap;
  const kMap = new WeakMap();
  Module.SourceMap = class SourceMap {
    constructor(payload, { lineLengths } = kEmptyObject) {
      RealSourceMap ??= n.part('sourceMap')(n);
      kMap.set(this, new RealSourceMap(payload, { lineLengths }));
    }

    get payload() {
      return kMap.get(this).payload;
    }

    get lineLengths() {
      return kMap.get(this).lineLengths;
    }

    findEntry(lineOffset, columnOffset) {
      return kMap.get(this).findEntry(lineOffset, columnOffset);
    }

    findOrigin(lineNumber, columnNumber) {
      return kMap.get(this).findOrigin(lineNumber, columnNumber);
    }
  };

  Module.getSourceMapsSupport = function getSourceMapsSupport() {
    // Return a read-only object.
    return sourceMapsSupport;
  };

  const validateBoolean = (value, name) => {
    if (typeof value !== 'boolean') {
      throw new ERR_INVALID_ARG_TYPE(name, 'boolean', value);
    }
  };

  Module.setSourceMapsSupport = function setSourceMapsSupport(enabled, options = kEmptyObject) {
    validateBoolean(enabled, 'enabled');
    validateObject(options, 'options');

    const { nodeModules = false, generatedCode = false } = options;
    validateBoolean(nodeModules, 'options.nodeModules');
    validateBoolean(generatedCode, 'options.generatedCode');
    if (enabled) {
      // The stack of an error would have to name the original places.
      throw new ERR_METHOD_NOT_IMPLEMENTED('module.setSourceMapsSupport(true)');
    }
    sourceMapsSupport = Object.freeze({ __proto__: null, enabled, nodeModules, generatedCode });
  };

  // (node does this at the start of the program: no change of `process.env` is before it.)
  initPaths(n.home, n.nodePath, n.execPath);

  // ---- the ways in from Rust ---------------------------------------------------------------------------

  const {
    _load, _resolveFilename, _findPath, _resolveLookupPaths, _nodeModulePaths, _pathCache,
  } = Module;
  const { load, require: requireMethod, _compile } = prototype;
  const defaultStat = _stat;
  const defaultReadPackage = _readPackage;

  // Has the program changed nothing that a load can see? (The extensions and `module.paths` are the
  // check of Rust.) After the first change, this file loads all modules: it keeps what a hook gave.
  let changedOnce = false;
  const isPlain = () => !(changedOnce ||= !isUnchanged());
  const isUnchanged = () => Module._load === _load &&
    Module._resolveFilename === _resolveFilename &&
    Module._findPath === _findPath &&
    Module._resolveLookupPaths === _resolveLookupPaths &&
    Module._nodeModulePaths === _nodeModulePaths &&
    Module._cache === cache &&
    Module._extensions === extensions &&
    Module._pathCache === _pathCache &&
    prototype.load === load &&
    prototype.require === requireMethod &&
    prototype._compile === _compile &&
    !patched &&
    _stat === defaultStat &&
    _readPackage === defaultReadPackage &&
    (hooks === undefined || (hooks.resolveHooks.length === 0 && hooks.loadHooks.length === 0));

  // `require(request)` in `module`: its exports, or `enter` itself for the way in Rust. `changed`: Rust
  // saw a change.
  function enter(module, request, changed) {
    changedOnce ||= changed;
    if (isPlain() && module.require === requireMethod) {
      return enter;
    }
    return module.require(request);
  }

  // `require.resolve(request, options)`: the same.
  function resolve(module, request, options, changed) {
    if (!changed && (options === undefined || options === null) && isPlain()) {
      return enter;
    }
    validateString(request, 'request');
    const { filename, url } = resolveForCJSWithHooks(
      request, module, /* isMain */ false, {
        __proto__: null,
        shouldSkipModuleHooks: false,
        requireResolveOptions: options ?? {},
      });
    if (url === request && request.startsWith('node:')) {
      return url;
    }
    return filename;
  }

  function paths(module, request) {
    validateString(request, 'request');
    return Module._resolveLookupPaths(request, module);
  }

  // cjsEmplaceModuleCacheEntry of lib/internal/modules/esm/translators.js.
  function emplace(filename) {
    let cjsMod = Module._cache[filename];
    if (cjsMod) {
      return cjsMod;
    }

    cjsMod = new Module(filename);
    cjsMod.filename = filename;
    cjsMod.paths = Module._nodeModulePaths(cjsMod.path);
    cjsMod[kIsCachedByESMLoader] = true;
    Module._cache[filename] = cjsMod;

    return cjsMod;
  }

  // The exports of the CommonJS file that `import` names, when its module runs: `enter` for the way in
  // Rust. `name`: the name of the module, `filename`: its file.
  function imported(name, filename, changed) {
    changedOnce ||= changed;
    const known = hooks?.translated(name);
    if (known === undefined && isPlain()) {
      return enter;
    }
    filename = known?.filename ?? filename;
    const module = known?.module ?? emplace(filename);
    const own = fieldsOf(module);
    if (!module.loaded) {
      const options = { __proto__: null, shouldSkipModuleHooks: true };
      if (known?.resolved) {
        options.resolved = { __proto__: null, filename, format: known.format, url: known.url };
        options.source = known.source;
      } else if (/\.c?ts$/.test(filename)) {
        // `import` gives `_compile` the text without the types.
        own.source ??= n.withoutTypes(`${defaultLoadImpl(filename)}`, filename);
      }
      const exports = Module._load(filename, undefined, false, options);
      // Patched Module._load implementations may return exports without updating the
      // ESM-created cache entry. Mirror the returned value into the translator-owned
      // module so the synthetic module namespace observes the loaded exports.
      if (!module.loaded) {
        module.exports = exports;
        module.loaded = true;
      }
      own.exported = exports;
    }
    const exports = own.exported !== undefined ? own.exported : module.exports;
    own.exported = undefined;
    return exports;
  }

  const internal = {
    Module,
    ERR_METHOD_NOT_IMPLEMENTED,
    ERR_UNKNOWN_BUILTIN_MODULE,
    ERR_UNKNOWN_MODULE_FORMAT,
    ERR_INVALID_MODULE_SPECIFIER,
    canBeRequiredByUsers,
    canBeRequiredWithoutScheme,
    emplace,
    fieldsOf,
    findLongestRegisteredExtension,
    isURL,
    kFormat,
    kURL,
    loadSource,
    normalizeRequirableId,
    resolveForCJSWithHooks,
  };

  return {
    Module,
    load: _load,
    require: requireMethod,
    resolveFilename: _resolveFilename,
    enter,
    resolve,
    paths,
    imported,
    // import(): undefined while no hook is there, null in a node:vm context (an error in Rust), else the
    // type of the module ('' for JavaScript).
    link: (referrer, specifier, attributes, inContext) => {
      if (!hasResolveHooks() && !hasLoadHooks()) { return undefined; }
      return inContext ? null : hooks.link(referrer, specifier, attributes);
    },
    metaResolve: (referrer, specifier) =>
      (hasResolveHooks() ? hooks.metaResolve(referrer, specifier) : enter),
    loadJS,
    loadJSON,
    loadAddon,
  };
})
