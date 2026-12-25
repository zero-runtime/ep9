// The names of node:http, node:https, node:http2, node:net, node:tls, node:dns and node:zlib. ep9_rt
// has no body for these modules: their functions and classes are here so that a program that imports
// them links and starts (`vite`, which the vite plugins import for its helpers), and each throws an
// error with its own name when a program calls it. Real are the plain data (STATUS_CODES, METHODS, the
// constants of zlib, the error codes of dns, ...) and net.isIP, isIPv4, isIPv6 (ported from Node.js
// lib/internal/net.js). The data are those of node v24.22.1. MIT (THIRD-PARTY-LICENSE, "Node.js").
//
// The kind of an entry follows from its name: `Agent` is a class, `createServer` a function, `NODATA`
// data. A name whose value would be an object with work behind it (globalAgent, http2.constants,
// tls.rootCertificates, tls.DEFAULT_CIPHERS) is an accessor that throws, and no named export.
//
// The completion value is a function (n) -> the exports of the module n.id; n.names are its names
// (node/net_names.rs).
(function (n) {
  'use strict';

  const { makeNodeErrorWithCode } = n.errors();
  const ERR_METHOD_NOT_IMPLEMENTED = makeNodeErrorWithCode(Error, 'ERR_METHOD_NOT_IMPLEMENTED',
    (what) => `ep9 has no ${what} yet`);
  const mod = n.id.slice('node:'.length);

  function notBuiltFunction(name, where) {
    const f = function() {
      throw new ERR_METHOD_NOT_IMPLEMENTED(`${where}${name}()`);
    };
    return Object.defineProperty(f, 'name', { __proto__: null, value: name, configurable: true });
  }

  function notBuiltClass(name) {
    return {
      [name]: class {
        constructor() {
          throw new ERR_METHOD_NOT_IMPLEMENTED(`class ${mod}.${name}`);
        }
      },
    }[name];
  }

  function notBuiltValue(o, name) {
    Object.defineProperty(o, name, {
      __proto__: null,
      configurable: true,
      enumerable: false, // (node: true) a copy of the module does not read it
      get() {
        throw new ERR_METHOD_NOT_IMPLEMENTED(`${mod}.${name}`);
      },
    });
  }

  // ---- lib/internal/net.js ----

  function addresses() {
    // IPv4 Segment
    const v4Seg = '(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9][0-9]|[0-9])';
    const v4Str = `(?:${v4Seg}\\.){3}${v4Seg}`;
    const IPv4Reg = new RegExp(`^${v4Str}$`);

    // IPv6 Segment
    const v6Seg = '(?:[0-9a-fA-F]{1,4})';
    const IPv6Reg = new RegExp('^(?:' +
      `(?:${v6Seg}:){7}(?:${v6Seg}|:)|` +
      `(?:${v6Seg}:){6}(?:${v4Str}|:${v6Seg}|:)|` +
      `(?:${v6Seg}:){5}(?::${v4Str}|(?::${v6Seg}){1,2}|:)|` +
      `(?:${v6Seg}:){4}(?:(?::${v6Seg}){0,1}:${v4Str}|(?::${v6Seg}){1,3}|:)|` +
      `(?:${v6Seg}:){3}(?:(?::${v6Seg}){0,2}:${v4Str}|(?::${v6Seg}){1,4}|:)|` +
      `(?:${v6Seg}:){2}(?:(?::${v6Seg}){0,3}:${v4Str}|(?::${v6Seg}){1,5}|:)|` +
      `(?:${v6Seg}:){1}(?:(?::${v6Seg}){0,4}:${v4Str}|(?::${v6Seg}){1,6}|:)|` +
      `(?::(?:(?::${v6Seg}){0,5}:${v4Str}|(?::${v6Seg}){1,7}|:))` +
    ')(?:%[0-9a-zA-Z-.:]{1,})?$');

    /**
     * @param {string} s
     * @returns {boolean}
     */
    function isIPv4(s) {
      return IPv4Reg.test(s);
    }

    /**
     * @param {string} s
     * @returns {boolean}
     */
    function isIPv6(s) {
      return IPv6Reg.test(s);
    }

    /**
     * @param {string} s
     * @returns {4|6|0}
     */
    function isIP(s) {
      if (isIPv4(s)) return 4;
      if (isIPv6(s)) return 6;
      return 0;
    }

    return { isIP, isIPv4, isIPv6 };
  }

  // The data, by module.
  const data = {
    'node:http': () => ({
      maxHeaderSize: 16384,
      MessageEvent: n.messageEvent(),
      STATUS_CODES: {
        100: 'Continue', 101: 'Switching Protocols', 102: 'Processing', 103: 'Early Hints', 200: 'OK',
        201: 'Created', 202: 'Accepted', 203: 'Non-Authoritative Information', 204: 'No Content',
        205: 'Reset Content', 206: 'Partial Content', 207: 'Multi-Status', 208: 'Already Reported',
        226: 'IM Used', 300: 'Multiple Choices', 301: 'Moved Permanently', 302: 'Found', 303: 'See Other',
        304: 'Not Modified', 305: 'Use Proxy', 307: 'Temporary Redirect', 308: 'Permanent Redirect',
        400: 'Bad Request', 401: 'Unauthorized', 402: 'Payment Required', 403: 'Forbidden', 404: 'Not Found',
        405: 'Method Not Allowed', 406: 'Not Acceptable', 407: 'Proxy Authentication Required',
        408: 'Request Timeout', 409: 'Conflict', 410: 'Gone', 411: 'Length Required',
        412: 'Precondition Failed', 413: 'Payload Too Large', 414: 'URI Too Long',
        415: 'Unsupported Media Type', 416: 'Range Not Satisfiable', 417: 'Expectation Failed',
        418: "I'm a Teapot", 421: 'Misdirected Request', 422: 'Unprocessable Entity', 423: 'Locked',
        424: 'Failed Dependency', 425: 'Too Early', 426: 'Upgrade Required', 428: 'Precondition Required',
        429: 'Too Many Requests', 431: 'Request Header Fields Too Large',
        451: 'Unavailable For Legal Reasons', 500: 'Internal Server Error', 501: 'Not Implemented',
        502: 'Bad Gateway', 503: 'Service Unavailable', 504: 'Gateway Timeout',
        505: 'HTTP Version Not Supported', 506: 'Variant Also Negotiates', 507: 'Insufficient Storage',
        508: 'Loop Detected', 509: 'Bandwidth Limit Exceeded', 510: 'Not Extended',
        511: 'Network Authentication Required',
      },
      METHODS: [
        'ACL', 'BIND', 'CHECKOUT', 'CONNECT', 'COPY', 'DELETE', 'GET', 'HEAD', 'LINK', 'LOCK', 'M-SEARCH',
        'MERGE', 'MKACTIVITY', 'MKCALENDAR', 'MKCOL', 'MOVE', 'NOTIFY', 'OPTIONS', 'PATCH', 'POST',
        'PROPFIND', 'PROPPATCH', 'PURGE', 'PUT', 'QUERY', 'REBIND', 'REPORT', 'SEARCH', 'SOURCE',
        'SUBSCRIBE', 'TRACE', 'UNBIND', 'UNLINK', 'UNLOCK', 'UNSUBSCRIBE',
      ],
    }),
    'node:https': () => ({}),
    'node:http2': () => ({ sensitiveHeaders: Symbol('sensitiveHeaders') }),
    'node:net': addresses,
    'node:tls': () => ({
      CLIENT_RENEG_LIMIT: 3,
      CLIENT_RENEG_WINDOW: 600,
      DEFAULT_ECDH_CURVE: 'auto',
      DEFAULT_MIN_VERSION: 'TLSv1.2',
      DEFAULT_MAX_VERSION: 'TLSv1.3',
    }),
    'node:dns': () => {
      const codes = {
        ADDRCONFIG: 1024, ALL: 256, V4MAPPED: 2048, NODATA: 'ENODATA', FORMERR: 'EFORMERR',
        SERVFAIL: 'ESERVFAIL', NOTFOUND: 'ENOTFOUND', NOTIMP: 'ENOTIMP', REFUSED: 'EREFUSED',
        BADQUERY: 'EBADQUERY', BADNAME: 'EBADNAME', BADFAMILY: 'EBADFAMILY', BADRESP: 'EBADRESP',
        CONNREFUSED: 'ECONNREFUSED', TIMEOUT: 'ETIMEOUT', EOF: 'EOF', FILE: 'EFILE', NOMEM: 'ENOMEM',
        DESTRUCTION: 'EDESTRUCTION', BADSTR: 'EBADSTR', BADFLAGS: 'EBADFLAGS', NONAME: 'ENONAME',
        BADHINTS: 'EBADHINTS', NOTINITIALIZED: 'ENOTINITIALIZED', LOADIPHLPAPI: 'ELOADIPHLPAPI',
        ADDRGETNETWORKPARAMS: 'EADDRGETNETWORKPARAMS', CANCELLED: 'ECANCELLED',
      };
      const promises = {};
      const names =
        'lookup lookupService Resolver getDefaultResultOrder setDefaultResultOrder setServers getServers resolve ' +
        'resolve4 resolve6 resolveAny resolveCaa resolveCname resolveMx resolveNaptr resolveNs resolvePtr resolveSoa ' +
        'resolveSrv resolveTlsa resolveTxt reverse';
      for (const name of names.split(' ')) {
        promises[name] = name === 'Resolver' ? notBuiltClass(name) : notBuiltFunction(name, 'dns.promises.');
      }
      return { ...codes, promises: Object.assign(promises, codes) };
    },
    'node:zlib': () => {
      const codes = {
        Z_OK: 0, Z_STREAM_END: 1, Z_NEED_DICT: 2, Z_ERRNO: -1, Z_STREAM_ERROR: -2, Z_DATA_ERROR: -3,
        Z_MEM_ERROR: -4, Z_BUF_ERROR: -5, Z_VERSION_ERROR: -6,
      };
      for (const key of Object.keys(codes)) codes[codes[key]] = key;
      const constants = Object.assign({ __proto__: null }, {
        Z_NO_FLUSH: 0, Z_PARTIAL_FLUSH: 1, Z_SYNC_FLUSH: 2, Z_FULL_FLUSH: 3, Z_FINISH: 4, Z_BLOCK: 5,
        Z_OK: 0, Z_STREAM_END: 1, Z_NEED_DICT: 2, Z_ERRNO: -1, Z_STREAM_ERROR: -2, Z_DATA_ERROR: -3,
        Z_MEM_ERROR: -4, Z_BUF_ERROR: -5, Z_VERSION_ERROR: -6, Z_NO_COMPRESSION: 0, Z_BEST_SPEED: 1,
        Z_BEST_COMPRESSION: 9, Z_DEFAULT_COMPRESSION: -1, Z_FILTERED: 1, Z_HUFFMAN_ONLY: 2, Z_RLE: 3,
        Z_FIXED: 4, Z_DEFAULT_STRATEGY: 0, ZLIB_VERNUM: 4897, DEFLATE: 1, INFLATE: 2, GZIP: 3, GUNZIP: 4,
        DEFLATERAW: 5, INFLATERAW: 6, UNZIP: 7, BROTLI_DECODE: 8, BROTLI_ENCODE: 9, ZSTD_DECOMPRESS: 11,
        ZSTD_COMPRESS: 10, Z_MIN_WINDOWBITS: 8, Z_MAX_WINDOWBITS: 15, Z_DEFAULT_WINDOWBITS: 15,
        Z_MIN_CHUNK: 64, Z_MAX_CHUNK: Infinity, Z_DEFAULT_CHUNK: 16384, Z_MIN_MEMLEVEL: 1, Z_MAX_MEMLEVEL: 9,
        Z_DEFAULT_MEMLEVEL: 8, Z_MIN_LEVEL: -1, Z_MAX_LEVEL: 9, Z_DEFAULT_LEVEL: -1,
        BROTLI_OPERATION_PROCESS: 0, BROTLI_OPERATION_FLUSH: 1, BROTLI_OPERATION_FINISH: 2,
        BROTLI_OPERATION_EMIT_METADATA: 3, BROTLI_PARAM_MODE: 0, BROTLI_MODE_GENERIC: 0, BROTLI_MODE_TEXT: 1,
        BROTLI_MODE_FONT: 2, BROTLI_DEFAULT_MODE: 0, BROTLI_PARAM_QUALITY: 1, BROTLI_MIN_QUALITY: 0,
        BROTLI_MAX_QUALITY: 11, BROTLI_DEFAULT_QUALITY: 11, BROTLI_PARAM_LGWIN: 2,
        BROTLI_MIN_WINDOW_BITS: 10, BROTLI_MAX_WINDOW_BITS: 24, BROTLI_LARGE_MAX_WINDOW_BITS: 30,
        BROTLI_DEFAULT_WINDOW: 22, BROTLI_PARAM_LGBLOCK: 3, BROTLI_MIN_INPUT_BLOCK_BITS: 16,
        BROTLI_MAX_INPUT_BLOCK_BITS: 24, BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING: 4,
        BROTLI_PARAM_SIZE_HINT: 5, BROTLI_PARAM_LARGE_WINDOW: 6, BROTLI_PARAM_NPOSTFIX: 7,
        BROTLI_PARAM_NDIRECT: 8, BROTLI_DECODER_RESULT_ERROR: 0, BROTLI_DECODER_RESULT_SUCCESS: 1,
        BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT: 2, BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT: 3,
        BROTLI_DECODER_PARAM_DISABLE_RING_BUFFER_REALLOCATION: 0, BROTLI_DECODER_PARAM_LARGE_WINDOW: 1,
        BROTLI_DECODER_NO_ERROR: 0, BROTLI_DECODER_SUCCESS: 1, BROTLI_DECODER_NEEDS_MORE_INPUT: 2,
        BROTLI_DECODER_NEEDS_MORE_OUTPUT: 3, BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_NIBBLE: -1,
        BROTLI_DECODER_ERROR_FORMAT_RESERVED: -2, BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_META_NIBBLE: -3,
        BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_ALPHABET: -4,
        BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_SAME: -5, BROTLI_DECODER_ERROR_FORMAT_CL_SPACE: -6,
        BROTLI_DECODER_ERROR_FORMAT_HUFFMAN_SPACE: -7, BROTLI_DECODER_ERROR_FORMAT_CONTEXT_MAP_REPEAT: -8,
        BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_1: -9, BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_2: -10,
        BROTLI_DECODER_ERROR_FORMAT_TRANSFORM: -11, BROTLI_DECODER_ERROR_FORMAT_DICTIONARY: -12,
        BROTLI_DECODER_ERROR_FORMAT_WINDOW_BITS: -13, BROTLI_DECODER_ERROR_FORMAT_PADDING_1: -14,
        BROTLI_DECODER_ERROR_FORMAT_PADDING_2: -15, BROTLI_DECODER_ERROR_FORMAT_DISTANCE: -16,
        BROTLI_DECODER_ERROR_FORMAT_BLOCK_SWITCH: -17, BROTLI_DECODER_ERROR_DICTIONARY_NOT_SET: -19,
        BROTLI_DECODER_ERROR_INVALID_ARGUMENTS: -20, BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MODES: -21,
        BROTLI_DECODER_ERROR_ALLOC_TREE_GROUPS: -22, BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MAP: -25,
        BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_1: -26, BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_2: -27,
        BROTLI_DECODER_ERROR_ALLOC_BLOCK_TYPE_TREES: -30, BROTLI_DECODER_ERROR_UNREACHABLE: -31,
        ZSTD_e_continue: 0, ZSTD_e_flush: 1, ZSTD_e_end: 2, ZSTD_fast: 1, ZSTD_dfast: 2, ZSTD_greedy: 3,
        ZSTD_lazy: 4, ZSTD_lazy2: 5, ZSTD_btlazy2: 6, ZSTD_btopt: 7, ZSTD_btultra: 8, ZSTD_btultra2: 9,
        ZSTD_c_compressionLevel: 100, ZSTD_c_windowLog: 101, ZSTD_c_hashLog: 102, ZSTD_c_chainLog: 103,
        ZSTD_c_searchLog: 104, ZSTD_c_minMatch: 105, ZSTD_c_targetLength: 106, ZSTD_c_strategy: 107,
        ZSTD_c_enableLongDistanceMatching: 160, ZSTD_c_ldmHashLog: 161, ZSTD_c_ldmMinMatch: 162,
        ZSTD_c_ldmBucketSizeLog: 163, ZSTD_c_ldmHashRateLog: 164, ZSTD_c_contentSizeFlag: 200,
        ZSTD_c_checksumFlag: 201, ZSTD_c_dictIDFlag: 202, ZSTD_c_nbWorkers: 400, ZSTD_c_jobSize: 401,
        ZSTD_c_overlapLog: 402, ZSTD_d_windowLogMax: 100, ZSTD_CLEVEL_DEFAULT: 3, ZSTD_error_no_error: 0,
        ZSTD_error_GENERIC: 1, ZSTD_error_prefix_unknown: 10, ZSTD_error_version_unsupported: 12,
        ZSTD_error_frameParameter_unsupported: 14, ZSTD_error_frameParameter_windowTooLarge: 16,
        ZSTD_error_corruption_detected: 20, ZSTD_error_checksum_wrong: 22,
        ZSTD_error_literals_headerWrong: 24, ZSTD_error_dictionary_corrupted: 30,
        ZSTD_error_dictionary_wrong: 32, ZSTD_error_dictionaryCreation_failed: 34,
        ZSTD_error_parameter_unsupported: 40, ZSTD_error_parameter_combination_unsupported: 41,
        ZSTD_error_parameter_outOfBound: 42, ZSTD_error_tableLog_tooLarge: 44,
        ZSTD_error_maxSymbolValue_tooLarge: 46, ZSTD_error_maxSymbolValue_tooSmall: 48,
        ZSTD_error_stabilityCondition_notRespected: 50, ZSTD_error_stage_wrong: 60,
        ZSTD_error_init_missing: 62, ZSTD_error_memory_allocation: 64, ZSTD_error_workSpace_tooSmall: 66,
        ZSTD_error_dstSize_tooSmall: 70, ZSTD_error_srcSize_wrong: 72, ZSTD_error_dstBuffer_null: 74,
        ZSTD_error_noForwardProgress_destFull: 80, ZSTD_error_noForwardProgress_inputEmpty: 82,
      });
      return { codes: Object.freeze(codes), constants };
    },
  }[n.id]();

  const exports = {};
  for (const name of n.names) {
    if (Object.hasOwn(data, name)) {
      exports[name] = data[name];
    } else if (/^_?[A-Z]/.test(name)) {
      exports[name] = notBuiltClass(name);
    } else {
      exports[name] = notBuiltFunction(name, `${mod}.`);
    }
  }
  const values = {
    'node:http': ['globalAgent'],
    'node:https': ['globalAgent'],
    'node:http2': ['constants'],
    'node:tls': ['rootCertificates', 'DEFAULT_CIPHERS'],
  };
  for (const name of values[n.id] ?? []) notBuiltValue(exports, name);
  if (mod === 'zlib') {
    // node: the names of the constants on the module itself, not enumerable (deprecated).
    for (const { 0: key, 1: value } of Object.entries(data.constants)) {
      if (!key.startsWith('BROTLI')) Object.defineProperty(exports, key, { __proto__: null, value });
    }
  }
  return exports;
})
