# Vendored hono for the HONO-SET programs

The HONO-SET programs (`tests/hono/*.mjs`, R40 W2-3) import `hono` from
`node_modules/hono` beside them. These files are test data: they never ship.

| Item | Value |
|---|---|
| Source | npm package `hono`, version 5.0.3 |
| Tarball | `hono-5.0.3.tgz`, 172,320 bytes |
| sha1 (npm `dist.shasum`) | `c183433da209283375eebd0e351c081f4473466e` |
| Integrity (npm `dist.integrity`) | `sha512-2xMH6gh8+aX9cAOtx+IflNZIwEHP5tvs7ENACWW07kyAIAdSqKl3XkfcTvZLfIgmAuPvhOSVcCW6toMOMpHANw==` |
| sha256 | `f0d6d06965550522f14a55907ce312f60de19bc50529472e89cbdae24af3bc08` |
| Licence | MIT (`node_modules/hono/LICENSE`; `THIRD-PARTY-LICENSE`, entry "hono (MIT)") |
| Check | `node .github/scripts/hono-vendor.mjs` (CI: the rt job, linux-x64 debug) |

The files are byte-identical to the tarball copies; no file has a header of ours. The one
changed file is `package.json` (below).

## Entries

The programs import these 28 entries of `exports`:

`.`, `./tiny`, `./quick`, `./http-exception`, `./router/reg-exp-router`,
`./router/trie-router`, `./router/pattern-router`, `./router/linear-router`,
`./router/smart-router`, `./cors`, `./secure-headers`, `./pretty-json`, `./logger`,
`./timing`, `./timeout`, `./body-limit`, `./powered-by`, `./combine`, `./method-not-allowed`,
`./cookie`, `./mount`, `./validator`, `./method-override`, `./html`, `./route`, `./csrf`,
`./bearer-auth`, `./basic-auth`.

The `dist` files below are the import closure of these entries (61 files, 111,879 bytes). No
file has a bare import; the check proves it.

## The package.json change

`package.json` keeps the keys `name`, `version`, `main`, `type`, `module`, `exports` and
`license`, in that order. `exports` has the 28 entries above, each `{ "default": <the
tarball's default target> }` (the `types` targets are dropped: no `.d.ts` file is here).
Dropped keys: `description`, `types`, `files`, `scripts`, `author`, `repository`,
`publishConfig`, `homepage`, `keywords`, `devDependencies`, `packageManager`, `engines`.

## Files

<!-- hono-vendor files begin -->
| File | Bytes | sha256 |
|---|---|---|
| `LICENSE` | 1101 | `a6ab98e5c77b9070c443eaff2ff81034a6f8cc05a7524d5098eb0f24defa0115` |
| `package.json` | 2446 | `7ba8af539f73a95aaaa1e092ac7466be5b18eda61eec97f34d9e97dbda848dd3` |
| `dist/compose.js` | 1212 | `b3bacf0d316529bcb7bf205cba02e64dc284e6f54a7f59bae8fa976ef187d6cf` |
| `dist/context.js` | 5509 | `6f438ff15f0453c954ee92d902db926341e772aa5838686f3b473a9d7fa18511` |
| `dist/helper/cookie/index.js` | 2489 | `fcb2a37f557ac35320064121cd4d060ccda664016e8e7c014a5770be59c9ef4e` |
| `dist/helper/html/index.js` | 1396 | `e9e7ec02534490daf6b0c4f336be0c443d39af210705891528b5421cb9fcafe4` |
| `dist/helper/route/index.js` | 1537 | `5419f88f15b4051e6ad3729c31f259a79ee2735962f683a2626cca2ca0b0b702` |
| `dist/hono-base.js` | 5423 | `59e3a000b37e87043e3e21bf6c9ac56ab5ad4ed8776452c3232dd6737051be12` |
| `dist/hono.js` | 526 | `0f116cd6ce388a82b153a1d857f41880c3a3249320eb7965ce7f5e2f973a5e85` |
| `dist/http-exception.js` | 471 | `d534767665b6012ea243b46729b3625f2244f1dfabced3919c9dd258c821953c` |
| `dist/index.js` | 136 | `3410221904b0a6be6a9b68133173b8ed1aa1354f0ab7f44ee1916baff65a9218` |
| `dist/jsx/constants.js` | 526 | `5f6de0f22996dc50827fc7b3b196faaa215975b649ed85c8a7979a50c026797c` |
| `dist/middleware/basic-auth/index.js` | 2390 | `ec60ff35a5f09a16bfb65ff74079ba3925250d89be9f4aa1dfcebc88b4a124c6` |
| `dist/middleware/bearer-auth/index.js` | 3670 | `38c1c0232b66ed63b9ca911098e83492d3457bbea9aedf7e013b9bdfbcc3df81` |
| `dist/middleware/body-limit/index.js` | 1334 | `6f76fb4807da3a443e034acd401b84b82b015bfc709db3681e146e79679ab530` |
| `dist/middleware/combine/index.js` | 1983 | `4fccc7856b0150b825d1b590d0d6361d37acbd5e60a9dc830a3918040681fed8` |
| `dist/middleware/cors/index.js` | 2597 | `45160b8acbb7301254289b48a3b58284ced5fc4c4f72e163470825a4f402b4e8` |
| `dist/middleware/csrf/index.js` | 1991 | `fa1c6ce3d36671de7748fd059d55b5d030eca99cb2b7625fc073ac0114af88c7` |
| `dist/middleware/logger/index.js` | 1119 | `e2b6d0533abba6f37d5c912b8c77a2bcbe7b45c9f46f9ba61397ad0410160680` |
| `dist/middleware/method-not-allowed/index.js` | 2289 | `d9fb83117abe035d663f4035a32e41a7254e60372cf8a007a61788702337b398` |
| `dist/middleware/method-override/index.js` | 3290 | `4754c78bc8816d2b8aa837686942c23420446825276b2ade285afba064ebbca7` |
| `dist/middleware/mount/index.js` | 1206 | `0afbc7c2751c92eff97a732c7c2fae812f5af258aa66e5fddaa56a095d82f1c4` |
| `dist/middleware/powered-by/index.js` | 248 | `636019221f57d8bcd66dcd32c71f11b294d80dc4df9ed83fcb97b99b5b0bdda4` |
| `dist/middleware/pretty-json/index.js` | 788 | `d4162360c5255fc7854939e61ffa6bd68d70e25774dbba49c468ff3a373ed337` |
| `dist/middleware/secure-headers/index.js` | 93 | `6d3881390ec386a9d8e81bb740dc40a25d20b7128f4761796c3ce0d74549faa5` |
| `dist/middleware/secure-headers/secure-headers.js` | 5766 | `c0be06abf2d3c25c25b907bfca3d873f2256a6a5c1a128abd74657520ce2036d` |
| `dist/middleware/timeout/index.js` | 663 | `01b81943a6b6696e60f83baba0261c00ac5cb8e85f3ecb46c22d0fce7a1b3133` |
| `dist/middleware/timing/index.js` | 139 | `67100dab6fc34ef790485cce002ebe38d95b2ea557f9d428e74e73419e57b0dd` |
| `dist/middleware/timing/timing.js` | 2794 | `c273c09540b3e04bda1fd3ca1a2fcd382f470d73cdab7e0f337eaeef81653198` |
| `dist/preset/quick.js` | 520 | `e4eb0fac67f0bdc4aae11cd4f4a004b6d8a2e1b3857ba7fcddc6f7e8b3f2b7e7` |
| `dist/preset/tiny.js` | 305 | `4251f282d5ed2073f2cd4161c354e93dd763889b482a993c5dda88540197a937` |
| `dist/request.js` | 4148 | `6d4672d24c2aa0188409159ffa02057b96d24ff4030db49baa9f63f4489885c8` |
| `dist/request/constants.js` | 112 | `983bf06a2f366ec289ddbc253008175a63eead569dc501b5adea98b9f8faf3a9` |
| `dist/router.js` | 468 | `4390760799468424235439ba02ba710a446097e9ca70700a65971549103ca60b` |
| `dist/router/linear-router/index.js` | 69 | `f5d068eefd19f467c93f5eacc7f45dc6e93205bf4dc2af76e707e8e226199dd6` |
| `dist/router/linear-router/router.js` | 4785 | `79dfdb74aa026d4b11c6b81690668c340784482a109f73e951fdec0b465a03a7` |
| `dist/router/pattern-router/index.js` | 71 | `2d6f5753d40866134bd48b971088d466459e4351cb5b1de6696a348bc2a37781` |
| `dist/router/pattern-router/router.js` | 1873 | `94187e88b85e9ed79171b59105bbb7c26ba8659f4fcaa368eb45a7c979258398` |
| `dist/router/reg-exp-router/index.js` | 228 | `822304b59df8cd453267e5335817db09e1d126307a4060afb465b4fa702c807d` |
| `dist/router/reg-exp-router/matcher.js` | 594 | `bbb976ff313449c4490290ef392ab0fe0cb01c5a1f93a4ba5baf47e26ad0036f` |
| `dist/router/reg-exp-router/node.js` | 3474 | `7b051bd257b87f8563e107b10d9c0aa4795e18320560a732c519c3853a0e4ca5` |
| `dist/router/reg-exp-router/prepared-router.js` | 3479 | `bb46442f847db4dcff49125adf3caefb322e19b97c42357209400393a91cd4af` |
| `dist/router/reg-exp-router/router.js` | 3355 | `c5b9aea00d63c4e958631401b9c4237a398f2140c55d2ac3c990c3d4d2730d64` |
| `dist/router/reg-exp-router/trie.js` | 1901 | `cb4345ff0715494d8c238f8f5ffc5a380aa8af49d1c8641d3a8ba6c7fa647436` |
| `dist/router/smart-router/index.js` | 67 | `66e237deef0c95fb2750b0c38d1b47e702c4af44d0fe0ee64c496fb2dc48a9a8` |
| `dist/router/smart-router/router.js` | 1338 | `545e65d0abf3d265678ad02478f1523610a2f361e338e9fe7abd6dbb54535dc8` |
| `dist/router/trie-router/index.js` | 65 | `0dba884522130fe101909713ef612ebd46da0ab030176259bd2cedd0a39fdd2e` |
| `dist/router/trie-router/node.js` | 4902 | `f1e57cb7fcb43cabd1bb3644c5445e3a64957572ba4ee69194197f36f2da9521` |
| `dist/router/trie-router/router.js` | 582 | `3b494794d0b000460a4bd27720493741a86b07710bb37750303047522093da4b` |
| `dist/router/utils.js` | 1070 | `4da978ace3649a6c48a1b57299584c4d05d8027c5bd1dc75271d9766ef6c7510` |
| `dist/utils/basic-auth.js` | 613 | `8e86558bea5f4336bbea28114a750c686f704457aea8a1684efc2b34a82a720d` |
| `dist/utils/body.js` | 2700 | `2a9f57a88ec6a61431d421daf8eae3e4e9ddcef8d513d4ba7f781898a3a16b74` |
| `dist/utils/buffer.js` | 1517 | `cbc3bf76f24d7d1319e9b8cbc347af0301d5778cd64f0ea6e869e0ce7e3379fb` |
| `dist/utils/color.js` | 287 | `d1025c70bb04ad3fc2c408049b497bcc78203c936481eb5f4281b1fe7062b7c0` |
| `dist/utils/constants.js` | 192 | `1c1d7851eab8ab4fef93876dd19875ae5b9471eb4f07e040ccf7360ace0115a0` |
| `dist/utils/cookie.js` | 5455 | `e290a98f94e0347760796133f0f0835de71f13de3eaecb7a2154fcb5caba7655` |
| `dist/utils/crypto.js` | 928 | `cd2ad39f936ad472b583e248d218ea0fbc0d10678feb629571421bd38c05734b` |
| `dist/utils/encode.js` | 866 | `b34d24030316e444a25c177a7d662db8f0418a19a55d2b08a2cd09c015d948bf` |
| `dist/utils/html.js` | 2842 | `e581a0d41c5b2f749fc27be3a10ba37de53b6898d6a0d7c80f0eb26c533aa7ac` |
| `dist/utils/mount.js` | 2899 | `c062baeaaf7f6a27becb6fa95c993acd5e0583f4813a91b86c3116b4fe4e96f1` |
| `dist/utils/url.js` | 5984 | `eb705da8e0340d84347332bf60d3f3eba8e7f1efa1aa2a1e601dd03c1c0bbc63` |
| `dist/validator/index.js` | 66 | `05426feb4e961243c849df152a018837f84797172b2a9fca6f94d4cd39e58b84` |
| `dist/validator/validator.js` | 2539 | `4221039c8f8b6bca7970e9efd1706cc149c20d84e5c2d0a13b2363db61367423` |
<!-- hono-vendor files end -->

## Update

1. `npm pack hono@<version>` (in a scratch folder).
2. Change the version, the tarball size and the 3 hashes above (npm `dist.shasum`,
   `dist.integrity`, and `sha256sum` of the tarball).
3. `node .github/scripts/hono-vendor.mjs --tarball <tgz> --write`: it writes `LICENSE`, the
   reduced `package.json`, the import closure of the entries and the table above, then runs
   all checks.
4. Run the HONO-SET programs on node 24.22.1 and on ep9rt (`cargo test --test e2e hono`).
