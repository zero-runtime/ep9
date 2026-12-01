// The --stats counts (tests/records.rs). The any share: one value typed any, one typed
// unknown, and one unresolved name (the error type). So this file has a type error.
declare const loose: any;
declare const opaque: unknown;
export const viaAny = loose;
export const viaUnknown = opaque;
export const viaError = missing;
