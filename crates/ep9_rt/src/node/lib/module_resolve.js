// Ported for ep9 from Node.js lib/internal/modules/esm/resolve.js (the fields `exports` and `imports` of a
// package.json) and lib/internal/modules/package_json_reader.js. Read from the sources in the node
// v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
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
// The parts of the resolution that module.js needs when a program changed a step of `require` or gave
// `paths`, and module.findPackageJSON(). Every other resolution is that of Rust (`module/resolve.rs`).
//
// ep9 changes: no primordials, no package map, no permission model. The package.json files are read and
// parsed here (node: in C++), each once for each path, as in node. A bare name in `imports` goes to the
// resolver in Rust.
//
// The completion value is a function (n, internal) -> the exports for module.js.
(function (n, internal) {
  'use strict';

  const {
    codes: { ERR_MISSING_ARGS },
    makeNodeErrorWithCode,
    validateString,
  } = n.errors();
  const { ERR_INVALID_MODULE_SPECIFIER, isURL } = internal;
  const path = n.load('node:path');
  const process = n.load('node:process');
  const { pathToFileURL, fileURLToPath, URL } = n.load('node:url');
  const hasOwn = (object, key) => Object.prototype.hasOwnProperty.call(object, key);

  const from = (base) => (base ? ` imported from ${base}` : '');
  const ERR_INVALID_PACKAGE_CONFIG = makeNodeErrorWithCode(Error, 'ERR_INVALID_PACKAGE_CONFIG',
    (path, base, message) => `Invalid package config ${path}${base ? ` while importing ${base}` : ''}` +
      `${message ? `. ${message}` : ''}`);
  const ERR_INVALID_PACKAGE_TARGET = makeNodeErrorWithCode(Error, 'ERR_INVALID_PACKAGE_TARGET',
    (pkgPath, key, target, isImport = false, base = undefined) => {
      const relError = typeof target === 'string' && !isImport && target.length && !target.startsWith('./');
      const end = `${from(base)}${relError ? '; targets must start with "./"' : ''}`;
      if (key === '.') {
        return `Invalid "exports" main target ${JSON.stringify(target)} defined ` +
          `in the package config ${pkgPath}package.json${end}`;
      }
      return `Invalid "${isImport ? 'imports' : 'exports'}" target ${JSON.stringify(target)} ` +
        `defined for '${key}' in the package config ${pkgPath}package.json${end}`;
    });
  const ERR_MODULE_NOT_FOUND = makeNodeErrorWithCode(Error, 'ERR_MODULE_NOT_FOUND',
    (path, base) => `Cannot find package '${path}' imported from ${base}`);
  const ERR_PACKAGE_IMPORT_NOT_DEFINED = makeNodeErrorWithCode(TypeError, 'ERR_PACKAGE_IMPORT_NOT_DEFINED',
    (specifier, packagePath, base) => `Package import specifier "${specifier}" is not defined${packagePath ?
      ` in package ${packagePath}package.json` : ''} imported from ${base}`);
  const ERR_PACKAGE_PATH_NOT_EXPORTED = makeNodeErrorWithCode(Error, 'ERR_PACKAGE_PATH_NOT_EXPORTED',
    (pkgPath, subpath, base = undefined) => (subpath === '.' ?
      `No "exports" main defined in ${pkgPath}package.json${from(base)}` :
      `Package subpath '${subpath}' is not defined by "exports" in ${pkgPath}package.json${from(base)}`));

  // ---- package_json_reader.js ---------------------------------------------------------------------------

  // The path of a package.json ─► what it says; `exists: false` for one that is not there is not kept.
  const packages = new Map();

  function parse(jsonPath) {
    let known = packages.get(jsonPath);
    if (known !== undefined) {
      return known;
    }
    const text = n.readText(jsonPath);
    if (text === undefined) {
      return undefined;
    }
    let json;
    try {
      json = JSON.parse(text);
    } catch {
      json = undefined;
    }
    if (typeof json !== 'object' || json === null || Array.isArray(json)) {
      // An error of node's C++ part: its stack does not name the code.
      const err = new Error(`Invalid package config ${jsonPath}.`);
      err.code = 'ERR_INVALID_PACKAGE_CONFIG';
      throw err;
    }
    const { name, main, type, exports, imports } = json;
    const data = { __proto__: null };
    if (typeof name === 'string') { data.name = name; }
    if (typeof main === 'string') { data.main = main; }
    data.type = type === 'module' || type === 'commonjs' ? type : 'none';
    if (exports !== undefined && (exports === null || typeof exports === 'object' || typeof exports === 'string')) {
      data.exports = exports ?? undefined;
    }
    if (typeof imports === 'object' && imports !== null) { data.imports = imports; }
    known = { data, exists: true, path: jsonPath };
    packages.set(jsonPath, known);
    return known;
  }

  function read(jsonPath) {
    const known = parse(jsonPath);
    if (known === undefined) {
      return { __proto__: null, type: 'none', exists: false, pjsonPath: jsonPath };
    }
    return { __proto__: null, ...known.data, exists: true, pjsonPath: known.path };
  }

  // A folder ─► the nearest package.json at or above it (null: there is none). As in node, the first file of a
  // folder looks, and the others take its answer.
  const nearest = new Map();

  function getNearestParentPackageJSON(checkPath) {
    const last = checkPath[checkPath.length - 1];
    const start = last === '/' || (n.windows && last === '\\') ? checkPath.slice(0, -1) : path.dirname(checkPath);
    let known = nearest.get(start);
    if (known === undefined) {
      for (let dir = start, up; known === undefined; dir = up) {
        known = parse(path.join(dir, 'package.json'));
        up = path.dirname(dir);
        if (up === dir) {
          known ??= null;
        }
      }
      nearest.set(start, known);
    }
    return known ?? { data: { __proto__: null, type: 'none' }, exists: false, path: checkPath };
  }

  // The package.json that rules over the file of the URL `resolved`.
  function getPackageScopeConfig(resolved) {
    let packageJSONUrl = new URL('./package.json', resolved);
    for (;;) {
      if (packageJSONUrl.pathname.endsWith('node_modules/package.json')) {
        break;
      }
      const known = parse(fileURLToPath(packageJSONUrl));
      if (known !== undefined) {
        return { __proto__: null, ...known.data, exists: true, pjsonPath: known.path };
      }
      const last = packageJSONUrl;
      packageJSONUrl = new URL('../package.json', packageJSONUrl);
      if (packageJSONUrl.pathname === last.pathname) {
        break;
      }
    }
    return { __proto__: null, pjsonPath: fileURLToPath(packageJSONUrl), exists: false, type: 'none' };
  }

  function parsePackageName(specifier, base) {
    let separatorIndex = specifier.indexOf('/');
    let validPackageName = true;
    let isScoped = false;
    if (specifier[0] === '@') {
      isScoped = true;
      if (separatorIndex === -1 || specifier.length === 0) {
        validPackageName = false;
      } else {
        separatorIndex = specifier.indexOf('/', separatorIndex + 1);
      }
    }

    const packageName = separatorIndex === -1 ? specifier : specifier.slice(0, separatorIndex);

    // Package name cannot have leading . and cannot have percent-encoding or
    // \\ separators.
    if (/^\.|%|\\/.exec(packageName) !== null) {
      validPackageName = false;
    }

    if (!validPackageName) {
      throw new ERR_INVALID_MODULE_SPECIFIER(specifier, 'is not a valid package name', fileURLToPath(base));
    }

    return { packageName, isScoped };
  }

  function getPackageJSONPath(specifier, base) {
    const { packageName, isScoped } = parsePackageName(specifier, base);

    // ResolveSelf
    const packageConfig = getPackageScopeConfig(base);
    if (packageConfig.exists && packageConfig.exports != null && packageConfig.name === packageName) {
      return packageConfig.pjsonPath;
    }

    let packageJSONUrl = new URL(`./node_modules/${packageName}/package.json`, base);
    let packageJSONPath = fileURLToPath(packageJSONUrl);
    let lastPath;
    do {
      // Check for !stat.isDirectory()
      if (n.stat(packageJSONPath.slice(0, packageJSONPath.length - 13)) !== 1) {
        lastPath = packageJSONPath;
        packageJSONUrl = new URL(
          `${isScoped ? '../' : ''}../../../node_modules/${packageName}/package.json`,
          packageJSONUrl,
        );
        packageJSONPath = fileURLToPath(packageJSONUrl);
        continue;
      }

      // Package match.
      return packageJSONPath;
    } while (packageJSONPath.length !== lastPath.length);

    throw new ERR_MODULE_NOT_FOUND(packageName, fileURLToPath(base));
  }

  function findPackageJSON(count, specifier, base) {
    if (count === 0) {
      throw new ERR_MISSING_ARGS('specifier');
    }
    try {
      specifier = `${specifier}`;
    } catch {
      validateString(specifier, 'specifier');
    }

    let parentURL = base;
    if (!isURL(base)) {
      validateString(base, 'base');
      parentURL = path.isAbsolute(base) ? pathToFileURL(base) : new URL(base);
    }

    if (specifier && specifier[0] !== '.' && specifier[0] !== '/' && !URL.canParse(specifier)) {
      // If `specifier` is a bare specifier.
      return getPackageJSONPath(specifier, parentURL);
    }

    let resolvedTarget;

    try {
      resolvedTarget = n.resolveImport(specifier, `${parentURL}`)[0];
    } catch (err) {
      if (err.code === 'ERR_UNSUPPORTED_DIR_IMPORT') {
        resolvedTarget = err.url;
      } else {
        throw err;
      }
    }

    return getNearestParentPackageJSON(fileURLToPath(resolvedTarget)).path;
  }

  // ---- esm/resolve.js -----------------------------------------------------------------------------------

  // The end of node's packageResolve for a name that `imports` gives.
  const packageResolve = (specifier, base, conditions) =>
    new URL(n.resolveImport(specifier, `${base}`, [...conditions])[0]);

  const emittedPackageWarnings = new Set();
  const doubleSlashRegEx = /[/\\][/\\]/;
  const invalidSegmentRegEx = /(^|\\|\/)((\.|%2e)(\.|%2e)?|(n|%6e|%4e)(o|%6f|%4f)(d|%64|%44)(e|%65|%45)(_|%5f)(m|%6d|%4d)(o|%6f|%4f)(d|%64|%44)(u|%75|%55)(l|%6c|%4c)(e|%65|%45)(s|%73|%53))?(\\|\/|$)/i;
  const deprecatedInvalidSegmentRegEx = /(^|\\|\/)((\.|%2e)(\.|%2e)?|(n|%6e|%4e)(o|%6f|%4f)(d|%64|%44)(e|%65|%45)(_|%5f)(m|%6d|%4d)(o|%6f|%4f)(d|%64|%44)(u|%75|%55)(l|%6c|%4c)(e|%65|%45)(s|%73|%53))(\\|\/|$)/i;
  const patternRegEx = /\*/g;

  function emitTrailingSlashPatternDeprecation(match, pjsonUrl, base) {
    if (process.noDeprecation) {
      return;
    }
    const pjsonPath = fileURLToPath(pjsonUrl);
    if (emittedPackageWarnings.has(pjsonPath + '|' + match)) { return; }
    emittedPackageWarnings.add(pjsonPath + '|' + match);
    process.emitWarning(
      `Use of deprecated trailing slash pattern mapping "${match}" in the ` +
      `"exports" field module resolution of the package at ${pjsonPath}${
        base ? ` imported from ${fileURLToPath(base)}` :
          ''}. Mapping specifiers ending in "/" is no longer supported.`,
      'DeprecationWarning',
      'DEP0155',
    );
  }

  function emitInvalidSegmentDeprecation(target, request, match, pjsonUrl, internal, base, isTarget) {
    if (process.noDeprecation) {
      return;
    }
    const pjsonPath = fileURLToPath(pjsonUrl);
    const double = doubleSlashRegEx.exec(isTarget ? target : request) !== null;
    process.emitWarning(
      `Use of deprecated ${double ? 'double slash' :
        'leading or trailing slash matching'} resolving "${target}" for module ` +
        `request "${request}" ${request !== match ? `matched to "${match}" ` : ''
        }in the "${internal ? 'imports' : 'exports'}" field module resolution of the package at ${
          pjsonPath}${base ? ` imported from ${fileURLToPath(base)}` : ''}.`,
      'DeprecationWarning',
      'DEP0166',
    );
  }

  function importNotDefined(specifier, packageJSONUrl, base) {
    return new ERR_PACKAGE_IMPORT_NOT_DEFINED(
      specifier, packageJSONUrl && fileURLToPath(new URL('.', packageJSONUrl)),
      fileURLToPath(base));
  }

  function exportsNotFound(subpath, packageJSONUrl, base) {
    return new ERR_PACKAGE_PATH_NOT_EXPORTED(
      fileURLToPath(new URL('.', packageJSONUrl)), subpath,
      base && fileURLToPath(base));
  }

  function throwInvalidSubpath(request, match, packageJSONUrl, internal, base) {
    const reason = `request is not a valid match in pattern "${match}" for the "${
      internal ? 'imports' : 'exports'}" resolution of ${
      fileURLToPath(packageJSONUrl)}`;
    throw new ERR_INVALID_MODULE_SPECIFIER(request, reason,
                                           base && fileURLToPath(base));
  }

  function invalidPackageTarget(
    subpath, target, packageJSONUrl, internal, base) {
    if (typeof target === 'object' && target !== null) {
      target = JSON.stringify(target, null, '');
    } else {
      target = `${target}`;
    }
    return new ERR_INVALID_PACKAGE_TARGET(
      fileURLToPath(new URL('.', packageJSONUrl)), subpath, target,
      internal, base && fileURLToPath(base));
  }

  function resolvePackageTargetString(
    target,
    subpath,
    match,
    packageJSONUrl,
    base,
    pattern,
    internal,
    isPathMap,
    conditions,
  ) {

    if (subpath !== '' && !pattern && target[target.length - 1] !== '/') {
      throw invalidPackageTarget(match, target, packageJSONUrl, internal, base);
    }

    if (!target.startsWith('./')) {
      if (internal &&
          target[0] !== '/' &&
          !target.startsWith('../')) {
        // No need to convert target to string, since it's already presumed to be
        if (!URL.canParse(target)) {
          const exportTarget = pattern ?
            target.replace(patternRegEx, () => subpath) :
            target + subpath;
          return packageResolve(
            exportTarget, packageJSONUrl, conditions);
        }
      }
      throw invalidPackageTarget(match, target, packageJSONUrl, internal, base);
    }

    if (invalidSegmentRegEx.exec(target.slice(2)) !== null) {
      if (deprecatedInvalidSegmentRegEx.exec(target.slice(2)) === null) {
        if (!isPathMap) {
          const request = pattern ?
            match.replace('*', () => subpath) :
            match + subpath;
          const resolvedTarget = pattern ?
            target.replace(patternRegEx, () => subpath) :
            target;
          emitInvalidSegmentDeprecation(resolvedTarget, request, match, packageJSONUrl, internal, base, true);
        }
      } else {
        throw invalidPackageTarget(match, target, packageJSONUrl, internal, base);
      }
    }

    const resolved = new URL(target, packageJSONUrl);
    const resolvedPath = resolved.pathname;
    const packagePath = new URL('.', packageJSONUrl).pathname;

    if (!resolvedPath.startsWith(packagePath)) {
      throw invalidPackageTarget(match, target, packageJSONUrl, internal, base);
    }

    if (subpath === '') { return resolved; }

    if (invalidSegmentRegEx.exec(subpath) !== null) {
      const request = pattern ? match.replace('*', () => subpath) : match + subpath;
      if (deprecatedInvalidSegmentRegEx.exec(subpath) === null) {
        if (!isPathMap) {
          const resolvedTarget = pattern ?
            target.replace(patternRegEx, () => subpath) :
            target;
          emitInvalidSegmentDeprecation(resolvedTarget, request, match, packageJSONUrl, internal, base, false);
        }
      } else {
        throwInvalidSubpath(request, match, packageJSONUrl, internal, base);
      }
    }

    if (pattern) {
      return new URL(
        resolved.href.replace(patternRegEx, () => subpath),
      );
    }

    return new URL(subpath, resolved);
  }

  function isArrayIndex(key) {
    const keyNum = +key;
    if (`${keyNum}` !== key) { return false; }
    return keyNum >= 0 && keyNum < 0xFFFF_FFFF;
  }

  function resolvePackageTarget(packageJSONUrl, target, subpath, packageSubpath,
                                base, pattern, internal, isPathMap, conditions) {
    if (typeof target === 'string') {
      return resolvePackageTargetString(
        target, subpath, packageSubpath, packageJSONUrl, base, pattern, internal,
        isPathMap, conditions);
    } else if (Array.isArray(target)) {
      if (target.length === 0) {
        return null;
      }

      let lastException;
      for (let i = 0; i < target.length; i++) {
        const targetItem = target[i];
        let resolveResult;
        try {
          resolveResult = resolvePackageTarget(
            packageJSONUrl, targetItem, subpath, packageSubpath, base, pattern,
            internal, isPathMap, conditions);
        } catch (e) {
          lastException = e;
          if (e.code === 'ERR_INVALID_PACKAGE_TARGET') {
            continue;
          }
          throw e;
        }
        if (resolveResult === undefined) {
          continue;
        }
        if (resolveResult === null) {
          lastException = null;
          continue;
        }
        return resolveResult;
      }
      if (lastException == null) {
        return lastException;
      }
      throw lastException;
    } else if (typeof target === 'object' && target !== null) {
      const keys = Object.getOwnPropertyNames(target);
      for (let i = 0; i < keys.length; i++) {
        const key = keys[i];
        if (isArrayIndex(key)) {
          throw new ERR_INVALID_PACKAGE_CONFIG(
            fileURLToPath(packageJSONUrl), base,
            '"exports" cannot contain numeric property keys.');
        }
      }
      for (let i = 0; i < keys.length; i++) {
        const key = keys[i];
        if (key === 'default' || conditions.has(key)) {
          const conditionalTarget = target[key];
          const resolveResult = resolvePackageTarget(
            packageJSONUrl, conditionalTarget, subpath, packageSubpath, base,
            pattern, internal, isPathMap, conditions);
          if (resolveResult === undefined) { continue; }
          return resolveResult;
        }
      }
      return undefined;
    } else if (target === null) {
      return null;
    }
    throw invalidPackageTarget(packageSubpath, target, packageJSONUrl, internal,
                               base);
  }

  function isConditionalExportsMainSugar(exports, packageJSONUrl, base) {
    if (typeof exports === 'string' || Array.isArray(exports)) { return true; }
    if (typeof exports !== 'object' || exports === null) { return false; }

    const keys = Object.getOwnPropertyNames(exports);
    let isConditionalSugar = false;
    let i = 0;
    for (let j = 0; j < keys.length; j++) {
      const key = keys[j];
      const curIsConditionalSugar = key === '' || key[0] !== '.';
      if (i++ === 0) {
        isConditionalSugar = curIsConditionalSugar;
      } else if (isConditionalSugar !== curIsConditionalSugar) {
        throw new ERR_INVALID_PACKAGE_CONFIG(
          fileURLToPath(packageJSONUrl), base,
          '"exports" cannot contain some keys starting with \'.\' and some not.' +
          ' The exports object must either be an object of package subpath keys' +
          ' or an object of main entry condition name keys only.');
      }
    }
    return isConditionalSugar;
  }

  function packageExportsResolve(
    packageJSONUrl, packageSubpath, packageConfig, base, conditions) {
    let { exports } = packageConfig;
    if (isConditionalExportsMainSugar(exports, packageJSONUrl, base)) {
      exports = { '.': exports };
    }

    if (hasOwn(exports, packageSubpath) &&
        !packageSubpath.includes('*') &&
        !packageSubpath.endsWith('/')) {
      const target = exports[packageSubpath];
      const resolveResult = resolvePackageTarget(
        packageJSONUrl, target, '', packageSubpath, base, false, false, false,
        conditions,
      );

      if (resolveResult == null) {
        throw exportsNotFound(packageSubpath, packageJSONUrl, base);
      }

      return resolveResult;
    }

    let bestMatch = '';
    let bestMatchSubpath;
    const keys = Object.getOwnPropertyNames(exports);
    for (let i = 0; i < keys.length; i++) {
      const key = keys[i];
      const patternIndex = key.indexOf('*');
      if (patternIndex !== -1 &&
          packageSubpath.startsWith(key.slice(0, patternIndex))) {
        // When this reaches EOL, this can throw at the top of the whole function:
        //
        // if (packageSubpath.endsWith('/'))
        //   throwInvalidSubpath(packageSubpath)
        //
            if (packageSubpath.endsWith('/')) {
          emitTrailingSlashPatternDeprecation(packageSubpath, packageJSONUrl,
                                              base);
        }
        const patternTrailer = key.slice(patternIndex + 1);
        if (packageSubpath.length >= key.length &&
            packageSubpath.endsWith(patternTrailer) &&
            patternKeyCompare(bestMatch, key) === 1 &&
            key.lastIndexOf('*') === patternIndex) {
          bestMatch = key;
          bestMatchSubpath = packageSubpath.slice(patternIndex, packageSubpath.length - patternTrailer.length);
        }
      }
    }

    if (bestMatch) {
      const target = exports[bestMatch];
      const resolveResult = resolvePackageTarget(
        packageJSONUrl,
        target,
        bestMatchSubpath,
        bestMatch,
        base,
        true,
        false,
        packageSubpath.endsWith('/'),
        conditions);

      if (resolveResult == null) {
        throw exportsNotFound(packageSubpath, packageJSONUrl, base);
      }
      return resolveResult;
    }

    throw exportsNotFound(packageSubpath, packageJSONUrl, base);
  }

  function patternKeyCompare(a, b) {
    const aPatternIndex = a.indexOf('*');
    const bPatternIndex = b.indexOf('*');
    const baseLenA = aPatternIndex === -1 ? a.length : aPatternIndex + 1;
    const baseLenB = bPatternIndex === -1 ? b.length : bPatternIndex + 1;
    if (baseLenA > baseLenB) { return -1; }
    if (baseLenB > baseLenA) { return 1; }
    if (aPatternIndex === -1) { return 1; }
    if (bPatternIndex === -1) { return -1; }
    if (a.length > b.length) { return -1; }
    if (b.length > a.length) { return 1; }
    return 0;
  }

  function packageImportsResolve(name, base, conditions) {
    if (name === '#' || name.endsWith('/')) {
      const reason = 'is not a valid internal imports specifier name';
      throw new ERR_INVALID_MODULE_SPECIFIER(name, reason, fileURLToPath(base));
    }
    let packageJSONUrl;
    const packageConfig = getPackageScopeConfig(base);
    if (packageConfig.exists) {
      packageJSONUrl = pathToFileURL(packageConfig.pjsonPath);
      const imports = packageConfig.imports;
      if (imports) {
        if (hasOwn(imports, name) &&
            !name.includes('*')) {
          const resolveResult = resolvePackageTarget(
            packageJSONUrl, imports[name], '', name, base, false, true, false,
            conditions,
          );
          if (resolveResult != null) {
            return resolveResult;
          }
        } else {
          let bestMatch = '';
          let bestMatchSubpath;
          const keys = Object.getOwnPropertyNames(imports);
          for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            const patternIndex = key.indexOf('*');
            if (patternIndex !== -1 &&
                name.startsWith(key.slice(0, patternIndex))) {
              const patternTrailer = key.slice(patternIndex + 1);
              if (name.length >= key.length &&
                  name.endsWith(patternTrailer) &&
                  patternKeyCompare(bestMatch, key) === 1 &&
                  key.lastIndexOf('*') === patternIndex) {
                bestMatch = key;
                bestMatchSubpath = name.slice(patternIndex, name.length - patternTrailer.length);
              }
            }
          }

          if (bestMatch) {
            const target = imports[bestMatch];
            const resolveResult = resolvePackageTarget(packageJSONUrl, target,
                                                       bestMatchSubpath,
                                                       bestMatch, base, true,
                                                       true, false, conditions);
            if (resolveResult != null) {
              return resolveResult;
            }
          }
        }
      }
    }
    throw importNotDefined(name, packageJSONUrl, base);
  }

  return {
    findPackageJSON,
    getNearestParentPackageJSON,
    packageExportsResolve,
    packageImportsResolve,
    read,
  };
})
