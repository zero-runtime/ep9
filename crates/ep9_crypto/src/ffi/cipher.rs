// Ported for ep9 from Node.js src/crypto/crypto_cipher.cc and crypto_aes.cc (v24.22.1).

//! Ciphers: a port of `CipherBase` of node's `src/crypto/crypto_cipher.cc`.

use std::ffi::c_int;

use super::err::OsslError;
use super::{c, err, fixed_text};
use crate::wiped::Wiped;

owned!(Ctx(c::EVP_CIPHER_CTX), c::EVP_CIPHER_CTX_free);

type Get = unsafe extern "C" fn() -> *const c::EVP_CIPHER;

/// How the bytes go through a cipher.
#[derive(Clone, Copy)]
enum Way {
    Evp(Get),
    /// AES key wrap (RFC 3394; `true`: with padding, RFC 5649) with a key of this many bytes.
    Wrap(usize, bool),
}

/// Whether this processor has instructions for AES, so that [`key_stream`] is faster than ChaCha20.
pub fn has_fast_aes() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("aes");
    #[cfg(target_arch = "aarch64")]
    return std::arch::is_aarch64_feature_detected!("aes");
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    false
}

/// Fills `out` with the stream of AES-256 in counter mode (the counter starts at 0) of `key`, which must be used once.
/// False: it did not work, and `out` has no random bytes.
#[must_use]
pub fn key_stream(key: &[u8; 32], out: &mut [u8]) -> bool {
    let mut schedule = std::mem::MaybeUninit::<c::AES_KEY>::zeroed();
    let (mut counter, mut rest, mut at) = ([0u8; 16], [0u8; 16], 0);
    out.fill(0);
    // SAFETY: the key has 256 bits; the first function writes the schedule, which the second one reads and the last one
    // wipes. The input and the output are the same `out.len()` bytes, which the function allows; the counter and the rest
    // of a block have 16 bytes.
    unsafe {
        if c::AES_set_encrypt_key(key.as_ptr(), 256, schedule.as_mut_ptr()) != 0 {
            return false;
        }
        c::AES_ctr128_encrypt(
            out.as_ptr(),
            out.as_mut_ptr(),
            out.len(),
            schedule.as_ptr(),
            counter.as_mut_ptr(),
            rest.as_mut_ptr(),
            &raw mut at,
        );
        c::OPENSSL_cleanse(schedule.as_mut_ptr().cast(), size_of::<c::AES_KEY>());
        c::OPENSSL_cleanse(rest.as_mut_ptr().cast(), rest.len());
    }
    true
}

/// The ciphers by their names, in the order of `getCiphers()`.
const ALL: &[(&str, Way)] = {
    use Way::{Evp, Wrap};
    &[
        ("aes-128-cbc", Evp(c::EVP_aes_128_cbc)),
        ("aes-128-ccm", Evp(c::EVP_aes_128_ccm)),
        ("aes-128-cfb", Evp(c::EVP_aes_128_cfb128)),
        ("aes-128-cfb1", Evp(c::EVP_aes_128_cfb1)),
        ("aes-128-cfb8", Evp(c::EVP_aes_128_cfb8)),
        ("aes-128-ctr", Evp(c::EVP_aes_128_ctr)),
        ("aes-128-ecb", Evp(c::EVP_aes_128_ecb)),
        ("aes-128-gcm", Evp(c::EVP_aes_128_gcm)),
        ("aes-128-ofb", Evp(c::EVP_aes_128_ofb)),
        ("aes-128-wrap", Wrap(16, false)),
        ("aes-128-wrap-pad", Wrap(16, true)),
        ("aes-192-cbc", Evp(c::EVP_aes_192_cbc)),
        ("aes-192-ccm", Evp(c::EVP_aes_192_ccm)),
        ("aes-192-cfb", Evp(c::EVP_aes_192_cfb128)),
        ("aes-192-cfb1", Evp(c::EVP_aes_192_cfb1)),
        ("aes-192-cfb8", Evp(c::EVP_aes_192_cfb8)),
        ("aes-192-ctr", Evp(c::EVP_aes_192_ctr)),
        ("aes-192-ecb", Evp(c::EVP_aes_192_ecb)),
        ("aes-192-gcm", Evp(c::EVP_aes_192_gcm)),
        ("aes-192-ofb", Evp(c::EVP_aes_192_ofb)),
        ("aes-192-wrap", Wrap(24, false)),
        ("aes-192-wrap-pad", Wrap(24, true)),
        ("aes-256-cbc", Evp(c::EVP_aes_256_cbc)),
        ("aes-256-ccm", Evp(c::EVP_aes_256_ccm)),
        ("aes-256-cfb", Evp(c::EVP_aes_256_cfb128)),
        ("aes-256-cfb1", Evp(c::EVP_aes_256_cfb1)),
        ("aes-256-cfb8", Evp(c::EVP_aes_256_cfb8)),
        ("aes-256-ctr", Evp(c::EVP_aes_256_ctr)),
        ("aes-256-ecb", Evp(c::EVP_aes_256_ecb)),
        ("aes-256-gcm", Evp(c::EVP_aes_256_gcm)),
        ("aes-256-ofb", Evp(c::EVP_aes_256_ofb)),
        ("aes-256-wrap", Wrap(32, false)),
        ("aes-256-wrap-pad", Wrap(32, true)),
        ("aes-256-xts", Evp(c::EVP_aes_256_xts)),
        ("aes128", Evp(c::EVP_aes_128_cbc)),
        ("aes128-wrap", Wrap(16, false)),
        ("aes128-wrap-pad", Wrap(16, true)),
        ("aes192", Evp(c::EVP_aes_192_cbc)),
        ("aes192-wrap", Wrap(24, false)),
        ("aes192-wrap-pad", Wrap(24, true)),
        ("aes256", Evp(c::EVP_aes_256_cbc)),
        ("aes256-wrap", Wrap(32, false)),
        ("aes256-wrap-pad", Wrap(32, true)),
        ("bf", Evp(c::EVP_bf_cbc)),
        ("bf-cbc", Evp(c::EVP_bf_cbc)),
        ("bf-cfb", Evp(c::EVP_bf_cfb64)),
        ("bf-ecb", Evp(c::EVP_bf_ecb)),
        ("bf-ofb", Evp(c::EVP_bf_ofb)),
        ("blowfish", Evp(c::EVP_bf_cbc)),
        ("cast", Evp(c::EVP_cast5_cbc)),
        ("cast-cbc", Evp(c::EVP_cast5_cbc)),
        ("cast5-cbc", Evp(c::EVP_cast5_cbc)),
        ("cast5-ecb", Evp(c::EVP_cast5_ecb)),
        ("chacha20", Evp(c::EVP_chacha20)),
        ("chacha20-poly1305", Evp(c::EVP_chacha20_poly1305)),
        ("des", Evp(c::EVP_des_cbc)),
        ("des-cbc", Evp(c::EVP_des_cbc)),
        ("des-ecb", Evp(c::EVP_des_ecb)),
        ("des-ede", Evp(c::EVP_des_ede)),
        ("des-ede-cbc", Evp(c::EVP_des_ede_cbc)),
        ("des-ede-ecb", Evp(c::EVP_des_ede)),
        ("des-ede3", Evp(c::EVP_des_ede3)),
        ("des-ede3-cbc", Evp(c::EVP_des_ede3_cbc)),
        ("des-ede3-ecb", Evp(c::EVP_des_ede3)),
        ("des3", Evp(c::EVP_des_ede3_cbc)),
        ("id-aes128-ccm", Evp(c::EVP_aes_128_ccm)),
        ("id-aes128-gcm", Evp(c::EVP_aes_128_gcm)),
        ("id-aes128-wrap", Wrap(16, false)),
        ("id-aes128-wrap-pad", Wrap(16, true)),
        ("id-aes192-ccm", Evp(c::EVP_aes_192_ccm)),
        ("id-aes192-gcm", Evp(c::EVP_aes_192_gcm)),
        ("id-aes192-wrap", Wrap(24, false)),
        ("id-aes192-wrap-pad", Wrap(24, true)),
        ("id-aes256-ccm", Evp(c::EVP_aes_256_ccm)),
        ("id-aes256-gcm", Evp(c::EVP_aes_256_gcm)),
        ("id-aes256-wrap", Wrap(32, false)),
        ("id-aes256-wrap-pad", Wrap(32, true)),
        ("rc2", Evp(c::EVP_rc2_cbc)),
        ("rc2-cbc", Evp(c::EVP_rc2_cbc)),
        ("rc4", Evp(c::EVP_rc4)),
    ]
};

/// The names of `getCiphers()`, sorted.
pub fn names() -> impl Iterator<Item = &'static str> {
    ALL.iter().map(|(name, _)| *name)
}

/// The way of the bytes: what node asks of it is in the functions below.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Stream,
    Ecb,
    Cbc,
    Cfb,
    Ofb,
    Ctr,
    Gcm,
    Ccm,
    Xts,
    Wrap,
    /// ChaCha20-Poly1305.
    Poly,
}

/// A cipher.
#[derive(Clone, Copy)]
pub struct Cipher {
    from: Way,
    mode: Mode,
    nid: i32,
    key: usize,
    iv: usize,
    block: usize,
}

impl Cipher {
    fn new(from: Way) -> Cipher {
        let get = match from {
            Way::Evp(get) => get,
            Way::Wrap(key, is_padded) => {
                let nid = match (key, is_padded) {
                    (16, false) => c::NID_id_aes128_wrap,
                    (24, false) => c::NID_id_aes192_wrap,
                    (32, false) => c::NID_id_aes256_wrap,
                    (16, true) => 897,
                    (24, true) => 900,
                    _ => 903,
                };
                return Cipher {
                    from,
                    mode: Mode::Wrap,
                    nid,
                    key,
                    iv: if is_padded { 4 } else { 8 },
                    block: 8,
                };
            }
        };
        // SAFETY: the functions give a fixed table of the library.
        unsafe {
            let e = get();
            let nid = c::EVP_CIPHER_nid(e);
            let mode = match c::EVP_CIPHER_mode(e) as i32 {
                _ if nid == c::NID_chacha20_poly1305 => Mode::Poly,
                c::EVP_CIPH_ECB_MODE => Mode::Ecb,
                c::EVP_CIPH_CBC_MODE => Mode::Cbc,
                c::EVP_CIPH_CFB_MODE => Mode::Cfb,
                c::EVP_CIPH_OFB_MODE => Mode::Ofb,
                c::EVP_CIPH_CTR_MODE => Mode::Ctr,
                c::EVP_CIPH_GCM_MODE => Mode::Gcm,
                c::EVP_CIPH_CCM_MODE => Mode::Ccm,
                c::EVP_CIPH_XTS_MODE => Mode::Xts,
                _ => Mode::Stream,
            };
            Cipher {
                from,
                mode,
                nid,
                key: c::EVP_CIPHER_key_length(e) as usize,
                // (the usual length for CCM is 12 bytes in OpenSSL, 13 here)
                iv: match mode {
                    Mode::Ccm => 12,
                    _ => c::EVP_CIPHER_iv_length(e) as usize,
                },
                block: c::EVP_CIPHER_block_size(e) as usize,
            }
        }
    }

    /// The cipher with this name, in large or small letters.
    pub fn of_name(name: &str) -> Option<Cipher> {
        let name = name.to_ascii_lowercase();
        let at = ALL.binary_search_by(|(n, _)| (*n).cmp(&name)).ok()?;
        ALL.get(at).map(|(_, from)| Cipher::new(*from))
    }

    pub fn of_nid(nid: i32) -> Option<Cipher> {
        (nid != 0)
            .then(|| ALL.iter().map(|(_, from)| Cipher::new(*from)))?
            .find(|cipher| cipher.nid == nid)
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn nid(&self) -> i32 {
        self.nid
    }

    pub fn key_len(&self) -> usize {
        self.key
    }

    pub fn iv_len(&self) -> usize {
        self.iv
    }

    pub fn block(&self) -> usize {
        self.block
    }

    /// The name of its number (`OBJ_nid2sn`).
    pub fn name(&self) -> &'static str {
        // SAFETY: a table of the library.
        unsafe { fixed_text(c::OBJ_nid2sn(self.nid)) }.unwrap_or_default()
    }

    /// The name of the mode in `getCipherInfo`.
    pub fn mode_name(&self) -> &'static str {
        match self.mode {
            Mode::Stream | Mode::Poly => "stream",
            Mode::Ecb => "ecb",
            Mode::Cbc => "cbc",
            Mode::Cfb => "cfb",
            Mode::Ofb => "ofb",
            Mode::Ctr => "ctr",
            Mode::Gcm => "gcm",
            Mode::Ccm => "ccm",
            Mode::Xts => "xts",
            Mode::Wrap => "wrap",
        }
    }

    pub fn is_aead(&self) -> bool {
        matches!(self.mode, Mode::Gcm | Mode::Ccm | Mode::Poly)
    }

    /// Whether the cipher takes a key of this many bytes.
    pub fn takes_key(&self, len: usize) -> bool {
        let Way::Evp(get) = self.from else {
            return len == self.key;
        };
        if len == self.key {
            return true;
        }
        let Ok(len) = c_int::try_from(len) else {
            return false;
        };
        // SAFETY: the context is ours; null key and IV: the function sets the cipher only.
        let done = unsafe {
            Ctx::of(c::EVP_CIPHER_CTX_new()).is_some_and(|ctx| {
                let none = std::ptr::null_mut();
                c::EVP_CipherInit_ex(
                    ctx.ptr(),
                    get(),
                    none,
                    std::ptr::null(),
                    std::ptr::null(),
                    1,
                ) == 1
                    && c::EVP_CIPHER_CTX_set_key_length(ctx.ptr(), len as _) == 1
            })
        };
        err::clear();
        done
    }

    fn evp(&self) -> Option<*const c::EVP_CIPHER> {
        match self.from {
            // SAFETY: a fixed table of the library.
            Way::Evp(get) => Some(unsafe { get() }),
            Way::Wrap(..) => None,
        }
    }

    /// The cipher for a key file with a passphrase: the formats need an IV.
    pub(crate) fn for_keys(name: &str) -> Option<*const c::EVP_CIPHER> {
        Cipher::of_name(name)?.evp()
    }
}

/// Why a cipher is not made, or a step of it fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// `ERR_CRYPTO_INVALID_IV`.
    Iv,
    /// `ERR_CRYPTO_INVALID_KEYLEN`.
    KeyLen,
    /// `ERR_CRYPTO_INVALID_AUTH_TAG`, with its text.
    Tag(String),
    /// `ERR_CRYPTO_INVALID_MESSAGELEN`.
    MessageLen,
    /// `ERR_CRYPTO_INVALID_STATE` of `final()` after `final()`.
    State,
    /// `ERR_MISSING_ARGS`: the text length of CCM.
    PlaintextLength,
    Ossl(OsslError),
}

impl Mode {
    /// node: `IsValidGCMTagLength`.
    fn is_gcm_tag(len: usize) -> bool {
        matches!(len, 4 | 8 | 12..=16)
    }
}

/// What does the work of a [`Crypter`].
enum Work {
    Evp(Ctx),
    Wrap(Wiped, Vec<u8>, bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagState {
    Unknown,
    SetByUser,
    Computed,
}

/// A cipher at work: `createCipheriv` and `createDecipheriv`.
pub struct Crypter {
    /// `None` after the end.
    work: Option<Work>,
    cipher: Cipher,
    encrypts: bool,
    tag: [u8; 16],
    tag_len: Option<usize>,
    tag_state: TagState,
    /// CCM: the longest message.
    most: usize,
    has_update: bool,
    has_failed: bool,
    /// CCM: the length of the message, if `setAAD` gave it.
    text_len: Option<usize>,
    /// The last block of a decryption, when `setAutoPadding(false)` came after it was read: it goes out as it is.
    held: Option<Wiped>,
    /// The bytes of the parts up to now.
    fed: u64,
    /// A cipher with blocks fills the last one.
    pads: bool,
}

/// The longest input of one call, as in node.
const MOST: usize = c_int::MAX as usize;

impl Crypter {
    /// `tag_len`: the option `authTagLength`. `name`: for the text of an error.
    pub fn new(
        cipher: Cipher,
        encrypts: bool,
        key: &[u8],
        iv: Option<&[u8]>,
        tag_len: Option<usize>,
        name: &str,
    ) -> Result<Crypter, Fault> {
        err::clear();
        let iv = iv.unwrap_or_default();
        let is_aead = cipher.is_aead();
        if iv.is_empty() && cipher.iv != 0 || !is_aead && !iv.is_empty() && iv.len() != cipher.iv {
            return Err(Fault::Iv);
        }
        if cipher.mode == Mode::Poly && iv.len() != cipher.iv {
            return Err(Fault::Iv);
        }
        let mut out = Crypter {
            work: None,
            cipher,
            encrypts,
            tag: [0; 16],
            tag_len: None,
            tag_state: TagState::Unknown,
            most: MOST,
            has_update: false,
            has_failed: false,
            text_len: None,
            held: None,
            fed: 0,
            pads: true,
        };
        let Some(evp) = cipher.evp() else {
            if key.len() != cipher.key {
                return Err(Fault::KeyLen);
            }
            let is_padded = matches!(cipher.from, Way::Wrap(_, true));
            out.work = Some(Work::Wrap(key.into(), iv.to_vec(), is_padded));
            return Ok(out);
        };
        let failed = || Fault::Ossl(OsslError::peeked("Failed to initialize cipher"));
        let enc = c_int::from(encrypts);
        let none = std::ptr::null_mut();
        // SAFETY: the context is ours, and each slice goes with a length that the cipher was told before it reads.
        unsafe {
            let ctx = Ctx::of(c::EVP_CIPHER_CTX_new()).ok_or_else(failed)?;
            let p = ctx.ptr();
            if c::EVP_CipherInit_ex(p, evp, none, std::ptr::null(), std::ptr::null(), enc) != 1 {
                return Err(failed());
            }
            if is_aead {
                out.start_aead(p, iv.len(), tag_len, name)?;
            }
            let key_len = c_int::try_from(key.len()).map_err(|_| Fault::KeyLen)?;
            if c::EVP_CIPHER_CTX_set_key_length(p, key_len as _) != 1
                || c::EVP_CIPHER_CTX_key_length(p) as usize != key.len()
            {
                err::clear();
                return Err(Fault::KeyLen);
            }
            let iv_ptr = if iv.is_empty() {
                std::ptr::null()
            } else {
                iv.as_ptr()
            };
            if c::EVP_CipherInit_ex(p, std::ptr::null(), none, key.as_ptr(), iv_ptr, enc) != 1 {
                return Err(failed());
            }
            out.work = Some(Work::Evp(ctx));
        }
        Ok(out)
    }

    /// node: `InitAuthenticated`.
    ///
    /// # Safety
    /// `p` is a live context with an AEAD cipher.
    unsafe fn start_aead(
        &mut self,
        p: *mut c::EVP_CIPHER_CTX,
        iv_len: usize,
        tag_len: Option<usize>,
        name: &str,
    ) -> Result<(), Fault> {
        let none = std::ptr::null_mut();
        let len = c_int::try_from(iv_len).map_err(|_| Fault::Iv)?;
        // SAFETY: the rule of this function; the numbers go by value.
        if unsafe { c::EVP_CIPHER_CTX_ctrl(p, c::EVP_CTRL_AEAD_SET_IVLEN, len, none) } != 1 {
            err::clear();
            return Err(Fault::Iv);
        }
        let mode = self.cipher.mode;
        if mode == Mode::Ccm {
            self.most = match iv_len {
                12 => 16_777_215,
                13 => 65_535,
                _ => MOST,
            };
        }
        let Some(len) = tag_len else {
            match mode {
                Mode::Gcm => {}
                Mode::Poly => self.tag_len = Some(16),
                _ => return Err(Fault::Tag(format!("authTagLength required for {name}"))),
            }
            return Ok(());
        };
        let is_right = match mode {
            Mode::Gcm => Mode::is_gcm_tag(len),
            Mode::Poly => (1..=16).contains(&len),
            // SAFETY: as above.
            _ => c_int::try_from(len).is_ok_and(|n| unsafe {
                c::EVP_CIPHER_CTX_ctrl(p, c::EVP_CTRL_AEAD_SET_TAG, n, none) == 1
            }),
        };
        if !is_right {
            err::clear();
            return Err(Fault::Tag(format!(
                "Invalid authentication tag length: {len}"
            )));
        }
        self.tag_len = Some(len);
        Ok(())
    }

    fn ctx(&self) -> Option<*mut c::EVP_CIPHER_CTX> {
        match &self.work {
            Some(Work::Evp(ctx)) => Some(ctx.ptr()),
            _ => None,
        }
    }

    /// The tag, after the end of an encryption.
    pub fn tag(&self) -> Option<&[u8]> {
        if self.work.is_some() || !self.encrypts || self.tag_state != TagState::Computed {
            return None;
        }
        self.tag.get(..self.tag_len?)
    }

    /// `setAuthTag`. `Ok(false)`: not in this state. `Ok(true)` with `is_short`: node warns (DEP0182).
    pub fn set_tag(&mut self, tag: &[u8]) -> Result<bool, Fault> {
        let Some(ctx) = self.ctx() else {
            return Ok(false);
        };
        if !self.cipher.is_aead() || self.encrypts || self.tag_state != TagState::Unknown {
            return Ok(false);
        }
        let len = tag.len();
        let is_right = match self.cipher.mode {
            Mode::Gcm => self.tag_len.is_none_or(|n| n == len) && Mode::is_gcm_tag(len),
            _ => self.tag_len == Some(len),
        };
        let Some(to) = self.tag.get_mut(..len).filter(|_| is_right) else {
            return Err(Fault::Tag(format!(
                "Invalid authentication tag length: {len}"
            )));
        };
        to.copy_from_slice(tag);
        self.tag_len = Some(len);
        // SAFETY: a live context; the function copies `len` bytes, at most 16.
        let done = unsafe {
            c::EVP_CIPHER_CTX_ctrl(
                ctx,
                c::EVP_CTRL_AEAD_SET_TAG,
                len as c_int,
                self.tag.as_mut_ptr().cast(),
            )
        };
        err::clear();
        if done != 1 {
            return Ok(false);
        }
        self.tag_state = TagState::SetByUser;
        Ok(true)
    }

    /// Whether it encrypts: then the text of the program goes in, else it comes out.
    pub fn encrypts(&self) -> bool {
        self.encrypts
    }

    /// GCM with no option `authTagLength`, and a tag of less than 16 bytes: node warns.
    pub fn warns_of_short_tag(&self, len: usize) -> bool {
        self.cipher.mode == Mode::Gcm
            && self.tag_len.is_none()
            && len != 16
            && !self.encrypts
            && self.tag_state == TagState::Unknown
            && self.work.is_some()
            && Mode::is_gcm_tag(len)
    }

    /// `setAAD`. `Ok(false)`: not in this state.
    pub fn set_aad(&mut self, data: &[u8], text_len: Option<usize>) -> Result<bool, Fault> {
        let Some(ctx) = self.ctx().filter(|_| self.cipher.is_aead()) else {
            return Ok(false);
        };
        if self.fed != 0 {
            // (too late. The library would fail from here on; in OpenSSL the message goes on)
            return Ok(data.is_empty() && self.cipher.mode != Mode::Ccm);
        }
        let Ok(len) = c_int::try_from(data.len()) else {
            return Ok(false);
        };
        let mut wrote = 0;
        let none = std::ptr::null_mut();
        if self.cipher.mode == Mode::Ccm {
            let text_len = text_len.ok_or(Fault::PlaintextLength)?;
            if text_len > self.most {
                return Err(Fault::MessageLen);
            }
            // SAFETY: a live context; null input and output give the length of the message to CCM.
            let done = unsafe {
                c::EVP_CipherUpdate(
                    ctx,
                    none,
                    &raw mut wrote,
                    std::ptr::null(),
                    text_len as c_int,
                )
            };
            if done != 1 {
                err::clear();
                return Ok(false);
            }
            self.text_len = Some(text_len);
        }
        // (an empty slice: a pointer that is not null, so that the call is no end of the message)
        // SAFETY: a live context; a null output means additional data, `len` bytes of it.
        let done = unsafe { c::EVP_CipherUpdate(ctx, none, &raw mut wrote, data.as_ptr(), len) };
        err::clear();
        Ok(done == 1)
    }

    /// The bytes that [`Crypter::update`] of `len` bytes needs as room.
    pub fn room(&self, len: usize) -> usize {
        let held = self.held.as_ref().map_or(0, |held| held.len());
        len + held
            + match self.cipher.mode {
                Mode::Wrap => 16,
                _ if self.cipher.block <= 1 => 0,
                _ => self.cipher.block,
            }
    }

    /// The count of bytes that [`Crypter::update`] makes of `len` more bytes, however many parts they come in. `None`
    /// for a cipher that takes its input in one part.
    pub fn makes(&self, len: u64) -> Option<u64> {
        if matches!(self.cipher.mode, Mode::Ccm | Mode::Xts | Mode::Wrap) {
            return None;
        }
        let block = self.cipher.block.max(1) as u64;
        // (with padding the last whole block waits for `final`, which reads the padding in it)
        let waits = u64::from(block > 1 && !self.encrypts && self.pads);
        let made = |all: u64| all.saturating_sub(waits) / block * block;
        let held = self.held.as_ref().map_or(0, |held| held.len() as u64);
        Some(made(self.fed + len) - made(self.fed) + held)
    }

    /// Whether a part with `len` bytes is too long: node counts a block more, also for a mode with blocks of 1 byte.
    fn is_too_long(&self, len: usize) -> bool {
        len + self.cipher.block.max(1) > MOST
    }

    /// `update`: the count of bytes in `out`, which has [`Crypter::room`] for `data.len()` bytes.
    pub fn update(&mut self, data: &[u8], out: &mut [u8]) -> Result<usize, Fault> {
        err::clear();
        let bad = || Fault::Ossl(OsslError::peeked("Trying to add data in unsupported state"));
        let mode = self.cipher.mode;
        if self.work.is_none() || self.is_too_long(data.len()) || out.len() < self.room(data.len())
        {
            return Err(bad());
        }
        if mode == Mode::Ccm && data.len() > self.most {
            return Err(Fault::MessageLen);
        }
        let opens_ccm = mode == Mode::Ccm && !self.encrypts;
        // (after a part of XTS that is too short the library would fail for good)
        if self.has_update && (opens_ccm || matches!(mode, Mode::Xts | Mode::Wrap))
            || mode == Mode::Xts && data.len() < 16
        {
            return Err(bad());
        }
        if mode == Mode::Ccm {
            // (with no `setAAD` the first part is the whole message. The library compares no length: it would seal a
            // message that says another length than it has)
            let text_len = *self.text_len.get_or_insert(data.len());
            self.has_failed |= data.len() != text_len || self.has_update && text_len != 0;
            self.has_update |= opens_ccm || !data.is_empty();
            if self.has_failed {
                return if opens_ccm { Ok(0) } else { Err(bad()) };
            }
            if self.encrypts && data.is_empty() {
                // (`final` seals it)
                return Ok(0);
            }
        }
        // (`setAutoPadding(false)` in the middle: the block that waited goes first)
        let held = self.held.take();
        let first = held.as_ref().map_or(0, |held| held.len());
        if let (Some(held), Some(to)) = (held, out.get_mut(..first)) {
            to.copy_from_slice(&held);
        }
        let out = out.get_mut(first..).unwrap_or_default();
        let wrote = match &self.work {
            Some(Work::Wrap(..)) if data.is_empty() => Some(0),
            Some(Work::Wrap(key, iv, is_padded)) => {
                wrap(key, iv, *is_padded, self.encrypts, data, out)
            }
            Some(Work::Evp(ctx)) => step(ctx, mode, data, out),
            None => None,
        };
        match wrote {
            Some(n) => {
                self.has_update |= matches!(mode, Mode::Xts | Mode::Wrap);
                self.fed += data.len() as u64;
                Ok(first + n)
            }
            // CCM: the tag is wrong; the program hears it at the end.
            None if opens_ccm => {
                err::clear();
                self.has_failed = true;
                Ok(0)
            }
            None => Err(bad()),
        }
    }

    /// `final`: the last bytes.
    pub fn end(&mut self) -> Result<Vec<u8>, Fault> {
        err::clear();
        let mode = self.cipher.mode;
        if let (Mode::Ccm, true, false, Some(Work::Evp(ctx))) =
            (mode, self.encrypts, self.has_update, &self.work)
        {
            // (a message with no byte)
            self.has_failed |=
                self.text_len.unwrap_or(0) != 0 || step(ctx, mode, &[], &mut []).is_none();
        }
        if let (Some(held), Some(_)) = (self.held.take(), &self.work) {
            self.work = None;
            return Ok(held.to_vec());
        }
        let Some(work) = self.work.take() else {
            return Err(Fault::State);
        };
        let text = match self.cipher.is_aead() {
            true => "Unsupported state or unable to authenticate data",
            false => "Unsupported state",
        };
        let bad = || Fault::Ossl(OsslError::peeked(text));
        if matches!(mode, Mode::Xts | Mode::Wrap) && !self.has_update
            || mode == Mode::Ccm && self.encrypts && self.has_failed
        {
            err::clear();
            return Err(bad());
        }
        let Work::Evp(ctx) = work else {
            return Ok(Vec::new());
        };
        let has_tag = self.tag_state == TagState::SetByUser;
        if !self.encrypts && self.cipher.is_aead() && !has_tag {
            return Err(bad());
        }
        if !self.encrypts && mode == Mode::Ccm {
            return match self.has_update && !self.has_failed {
                true => Ok(Vec::new()),
                false => Err(bad()),
            };
        }
        let mut out = vec![0u8; self.cipher.block.max(1)];
        let mut wrote: c_int = 0;
        // SAFETY: a live context; `out` has room for a block.
        let done = unsafe { c::EVP_CipherFinal_ex(ctx.ptr(), out.as_mut_ptr(), &raw mut wrote) };
        if done != 1 {
            crate::wiped::wipe(&mut out);
            if self.cipher.is_aead() {
                // (a wrong tag has node's own text)
                err::clear();
            }
            return Err(bad());
        }
        let wrote = usize::try_from(wrote).unwrap_or(0).min(out.len());
        if let Some(tail) = out.get_mut(wrote..) {
            crate::wiped::wipe(tail);
        }
        out.truncate(wrote);
        if self.encrypts && self.cipher.is_aead() {
            let len = self.tag_len.unwrap_or(16);
            self.tag_len = Some(len);
            // SAFETY: a live context; the function writes `len` bytes, at most 16.
            let done = unsafe {
                c::EVP_CIPHER_CTX_ctrl(
                    ctx.ptr(),
                    c::EVP_CTRL_AEAD_GET_TAG,
                    len as c_int,
                    self.tag.as_mut_ptr().cast(),
                )
            };
            if done != 1 {
                crate::wiped::wipe_vec(&mut out);
                return Err(bad());
            }
            self.tag_state = TagState::Computed;
        }
        Ok(out)
    }

    /// `setAutoPadding`. False after the end.
    pub fn set_padding(&mut self, is_on: bool) -> bool {
        match &self.work {
            // SAFETY: a live context. Its `final_` has more bytes than a block; `final_used` says if there is one in it,
            // which only a decryption with padding sets.
            Some(Work::Evp(ctx)) => unsafe {
                let inner = &mut *ctx.ptr();
                let block = inner
                    .final_
                    .get_mut(..self.cipher.block)
                    .unwrap_or_default();
                if !is_on && inner.final_used == 1 {
                    // (without padding the library forgets the block that it kept back for `final`)
                    self.held = Some(Wiped::from(&*block));
                    inner.final_used = 0;
                } else if is_on && let Some(held) = self.held.take() {
                    block.copy_from_slice(&held);
                    inner.final_used = 1;
                }
                self.pads = is_on;
                c::EVP_CIPHER_CTX_set_padding(ctx.ptr(), c_int::from(is_on)) == 1
            },
            Some(Work::Wrap(..)) => true,
            None => false,
        }
    }
}

/// A step of the library: the count of bytes in `out`, which has room for `data` and a block.
fn step(ctx: &Ctx, mode: Mode, data: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut wrote: c_int = 0;
    let len = c_int::try_from(data.len()).ok()?;
    let none = std::ptr::null_mut();
    // SAFETY: a live context; null input and output give the length of the message to CCM; the function writes at most
    // the input and a block.
    let done = unsafe {
        (mode != Mode::Ccm
            || c::EVP_CipherUpdate(ctx.ptr(), none, &raw mut wrote, std::ptr::null(), len) == 1)
            && c::EVP_CipherUpdate(
                ctx.ptr(),
                out.as_mut_ptr(),
                &raw mut wrote,
                data.as_ptr(),
                len,
            ) == 1
    };
    done.then_some(wrote as usize)
}

/// AES key wrap: the count of bytes in `out`.
fn wrap(
    key: &[u8],
    iv: &[u8],
    is_padded: bool,
    encrypts: bool,
    data: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let bits = u32::try_from(8 * key.len()).ok()?;
    let mut schedule = std::mem::MaybeUninit::<c::AES_KEY>::zeroed();
    // SAFETY: the key schedule is filled before it is read; each slice goes with its length, and `out` has 16 bytes
    // more than `data`, which is the most that a wrap adds.
    unsafe {
        let done = match encrypts {
            true => c::AES_set_encrypt_key(key.as_ptr(), bits as _, schedule.as_mut_ptr()),
            false => c::AES_set_decrypt_key(key.as_ptr(), bits as _, schedule.as_mut_ptr()),
        };
        if done != 0 {
            return None;
        }
        let k = schedule.as_ptr();
        let wrote = if is_padded {
            match encrypts {
                true => wrap_padded(k, iv, data, out),
                false => unwrap_padded(k, iv, data, out),
            }
        } else {
            let (to, from) = (out.as_mut_ptr(), data.as_ptr());
            let wrote = match encrypts {
                true => c::AES_wrap_key(k, iv.as_ptr(), to, from, data.len()),
                false => c::AES_unwrap_key(k, iv.as_ptr(), to, from, data.len()),
            };
            usize::try_from(wrote).ok()
        };
        c::OPENSSL_cleanse(schedule.as_mut_ptr().cast(), size_of::<c::AES_KEY>());
        wrote
    }
}

/// One block of AES in place.
///
/// # Safety
/// `k` is a live key schedule for this direction.
unsafe fn aes_block(k: *const c::AES_KEY, block: &mut [u8; 16], encrypts: bool) {
    let p = block.as_mut_ptr();
    // SAFETY: the rule of this function; a block has 16 bytes, and the library allows the same place for both.
    unsafe {
        match encrypts {
            true => c::AES_encrypt(p, p, k),
            false => c::AES_decrypt(p, p, k),
        }
    }
}

/// AES key wrap with padding (RFC 5649, section 4.1). The library has it with the usual IV only.
///
/// # Safety
/// `k` is a live key schedule to encrypt.
unsafe fn wrap_padded(
    k: *const c::AES_KEY,
    iv: &[u8],
    data: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    let len = u32::try_from(data.len()).ok().filter(|n| *n != 0)?;
    let mut first = [0u8; 8];
    first.get_mut(..4)?.copy_from_slice(iv);
    first.get_mut(4..)?.copy_from_slice(&len.to_be_bytes());
    let mut text = Wiped::new(data.len().next_multiple_of(8));
    text.get_mut(..data.len())?.copy_from_slice(data);
    if text.len() == 8 {
        let mut block = [0u8; 16];
        block.get_mut(..8)?.copy_from_slice(&first);
        block.get_mut(8..)?.copy_from_slice(&text);
        // SAFETY: the rule of this function.
        unsafe { aes_block(k, &mut block, true) };
        out.get_mut(..16)?.copy_from_slice(&block);
        return Some(16);
    }
    if out.len() < text.len() + 8 {
        return None;
    }
    // SAFETY: the rule of this function; `out` has 8 bytes more than `text`.
    let wrote = unsafe {
        c::AES_wrap_key(
            k,
            first.as_ptr(),
            out.as_mut_ptr(),
            text.as_ptr(),
            text.len(),
        )
    };
    usize::try_from(wrote).ok()
}

/// The way back (section 4.2): the IV, the length and the zeros after the text have to be right.
///
/// # Safety
/// `k` is a live key schedule to decrypt.
unsafe fn unwrap_padded(
    k: *const c::AES_KEY,
    iv: &[u8],
    data: &[u8],
    out: &mut [u8],
) -> Option<usize> {
    if iv.len() != 4 || data.len() < 16 || !data.len().is_multiple_of(8) || out.len() < data.len() {
        return None;
    }
    let count = data.len() / 8 - 1;
    let mut a: [u8; 8] = *data.first_chunk::<8>()?;
    let mut text = Wiped::from(data.get(8..)?.to_vec());
    let mut block = [0u8; 16];
    let ok = if count == 1 {
        block.copy_from_slice(data);
        // SAFETY: the rule of this function.
        unsafe { aes_block(k, &mut block, false) };
        if let (Some(head), Some(tail)) = (block.first_chunk::<8>(), block.get(8..)) {
            a = *head;
            text.copy_from_slice(tail);
            true
        } else {
            false
        }
    } else {
        let mut stepped = true;
        for step in (1..=6 * count as u64).rev() {
            let Some(word) = text
                .get_mut(8 * ((step as usize - 1) % count)..)
                .and_then(|s| s.first_chunk_mut::<8>())
            else {
                stepped = false;
                break;
            };
            let turned = u64::from_be_bytes(a) ^ step;
            let Some((b0, b1)) = block.split_at_mut_checked(8) else {
                stepped = false;
                break;
            };
            b0.copy_from_slice(&turned.to_be_bytes());
            b1.copy_from_slice(word);
            // SAFETY: the rule of this function.
            unsafe { aes_block(k, &mut block, false) };
            let (Some(head), Some(tail)) = (block.first_chunk::<8>(), block.last_chunk::<8>())
            else {
                stepped = false;
                break;
            };
            a = *head;
            *word = *tail;
        }
        stepped
    };
    crate::wiped::wipe(&mut block);
    if !ok {
        crate::wiped::wipe(&mut a);
        return None;
    }
    // Constant-time validation of IV, message length indicator (MLI), and zero padding (RFC 5649 section 4.2):
    // combine all checks with branchless masks and wipe `a` before any decision branch.
    let len_u32 = u32::from_be_bytes(*a.last_chunk::<4>().unwrap_or(&[0; 4]));
    let len_u64 = u64::from(len_u32);
    let min_len = (8 * (count - 1)) as u64;
    let max_len = (8 * count) as u64;
    let iv_head = a.first_chunk::<4>().unwrap_or(&[0; 4]);
    let iv_bad = u8::from(!super::memcmp_eq(iv_head, iv));
    let len_bad =
        ((1 - (min_len.wrapping_sub(len_u64) >> 63)) | (max_len.wrapping_sub(len_u64) >> 63)) as u8;
    let mut rest = 0u8;
    for (i, &b) in text.iter().enumerate() {
        let is_pad = 1u64 - ((i as u64).wrapping_sub(len_u64) >> 63);
        let mask = 0u8.wrapping_sub(std::hint::black_box(is_pad) as u8);
        rest |= b & mask;
    }
    crate::wiped::wipe(&mut a);
    let bad = std::hint::black_box(iv_bad | len_bad | rest);
    if bad != 0 {
        return None;
    }
    let len = len_u32 as usize;
    out.get_mut(..len)?.copy_from_slice(text.get(..len)?);
    Some(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_sorted() {
        assert!(names().is_sorted_by(|a, b| a < b));
    }

    #[test]
    fn unwrap_padded_validates_iv_len_and_padding() {
        let key = [0x42u8; 16];
        let iv = [0xa6, 0x59, 0x59, 0xa6];
        let mut enc_key = std::mem::MaybeUninit::<c::AES_KEY>::zeroed();
        let mut dec_key = std::mem::MaybeUninit::<c::AES_KEY>::zeroed();
        // SAFETY: `key` has 16 bytes (128 bits) and both `AES_KEY` buffers are valid pointers.
        unsafe {
            assert_eq!(
                c::AES_set_encrypt_key(key.as_ptr(), 128, enc_key.as_mut_ptr()),
                0
            );
            assert_eq!(
                c::AES_set_decrypt_key(key.as_ptr(), 128, dec_key.as_mut_ptr()),
                0
            );
        }
        // Round-trip across 1-block (1..=8) and multi-block (9..=25) message lengths.
        for msg_len in [1usize, 3, 7, 8, 9, 15, 16, 17, 24, 25] {
            let plain: Vec<u8> = (0..msg_len)
                .map(|i| (i as u8).wrapping_mul(13) ^ 0x5a)
                .collect();
            let mut wrapped = vec![0u8; msg_len.next_multiple_of(8) + 8];
            // SAFETY: `enc_key` was initialized for encryption above.
            let wlen = unsafe { wrap_padded(enc_key.as_ptr(), &iv, &plain, &mut wrapped) }.unwrap();
            let mut out = vec![0xee_u8; wlen];
            // SAFETY: `dec_key` was initialized for decryption above.
            let ulen = unsafe { unwrap_padded(dec_key.as_ptr(), &iv, &wrapped[..wlen], &mut out) }
                .unwrap();
            assert_eq!(ulen, msg_len);
            assert_eq!(&out[..ulen], plain.as_slice());

            // Wrong IV must fail without modifying `out`.
            let mut bad_iv = iv;
            bad_iv[3] ^= 1;
            let mut untouched = vec![0xcc_u8; wlen];
            // SAFETY: `dec_key` was initialized for decryption above.
            let res = unsafe {
                unwrap_padded(dec_key.as_ptr(), &bad_iv, &wrapped[..wlen], &mut untouched)
            };
            assert!(res.is_none());
            assert!(untouched.iter().all(|&b| b == 0xcc));
        }

        // Crafted single-block cases: bad MLI (0, 9), non-zero padding byte.
        for (mli, pad_byte) in [(0u32, 0u8), (9u32, 0u8), (5u32, 1u8)] {
            let mut blk = [0u8; 16];
            blk[..4].copy_from_slice(&iv);
            blk[4..8].copy_from_slice(&mli.to_be_bytes());
            blk[8..13].copy_from_slice(b"hello");
            blk[15] = pad_byte;
            // SAFETY: `enc_key` was initialized for encryption above.
            unsafe { aes_block(enc_key.as_ptr(), &mut blk, true) };
            let mut out = [0xbb_u8; 16];
            // SAFETY: `dec_key` was initialized for decryption above.
            let res = unsafe { unwrap_padded(dec_key.as_ptr(), &iv, &blk, &mut out) };
            assert!(res.is_none(), "mli={mli} pad_byte={pad_byte}");
            assert_eq!(out, [0xbb_u8; 16]);
        }

        // Crafted two-block case: MLI == 8 (must be > 8 * (count - 1) = 8) and non-zero padding byte.
        for (mli, pad_byte) in [(8u32, 0u8), (17u32, 0u8), (10u32, 0x80u8)] {
            let mut first = [0u8; 8];
            first[..4].copy_from_slice(&iv);
            first[4..8].copy_from_slice(&mli.to_be_bytes());
            let mut pt = [0u8; 16];
            pt[..10].fill(0x11);
            pt[15] = pad_byte;
            let mut wrapped = [0u8; 24];
            // SAFETY: `enc_key` is initialized; `first` is 8 bytes; `wrapped` has room for `pt.len() + 8`.
            let wrote = unsafe {
                c::AES_wrap_key(
                    enc_key.as_ptr(),
                    first.as_ptr(),
                    wrapped.as_mut_ptr(),
                    pt.as_ptr(),
                    pt.len(),
                )
            };
            assert_eq!(wrote, 24);
            let mut out = [0xdd_u8; 24];
            // SAFETY: `dec_key` was initialized for decryption above.
            let res = unsafe { unwrap_padded(dec_key.as_ptr(), &iv, &wrapped, &mut out) };
            assert!(res.is_none(), "2-block mli={mli} pad_byte={pad_byte}");
            assert_eq!(out, [0xdd_u8; 24]);
        }
    }
}
