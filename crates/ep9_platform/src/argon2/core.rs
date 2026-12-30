//! The Argon2 driver: pre-hashing, fill loop, finalization, [`Argon2`], and [`Hasher`].

use core::sync::atomic::{AtomicBool, Ordering};
use std::vec::Vec;

use super::blake2b::{Blake2b, blake2b_long};
use super::block::{Block, Instance, Position};
use super::error::Error;
use super::fill_block::{Backend, FillSegmentFn};
use super::memory::{Arena, Workspace, clear_internal_memory, clear_internal_memory_u64};
use super::params::{
    Algorithm, BLOCK_SIZE, PREHASH_DIGEST_LENGTH, PREHASH_SEED_LENGTH, Params, SYNC_POINTS, Version,
};

/// Pass trace hook for KAT tests: called after each pass with `(pass_index, whole_arena)`.
pub(super) type PassTrace<'a> = &'a mut dyn FnMut(u32, &[Block]);

// ---------------------------------------------------------------------------
// index_alpha
// ---------------------------------------------------------------------------

/// `index_alpha()`: compute the absolute reference block index within the target lane.
#[must_use]
pub(super) fn index_alpha(
    instance: &Instance,
    position: &Position,
    pseudo_rand: u32,
    same_lane: bool,
) -> u32 {
    if instance.lane_length == 0 {
        return 0;
    }

    let reference_area_size: u32 = if position.pass == 0 {
        if position.slice == 0 {
            position.index.wrapping_sub(1)
        } else if same_lane {
            position
                .slice
                .wrapping_mul(instance.segment_length)
                .wrapping_add(position.index)
                .wrapping_sub(1)
        } else {
            position
                .slice
                .wrapping_mul(instance.segment_length)
                .wrapping_sub(u32::from(position.index == 0))
        }
    } else if same_lane {
        instance
            .lane_length
            .wrapping_sub(instance.segment_length)
            .wrapping_add(position.index)
            .wrapping_sub(1)
    } else {
        instance
            .lane_length
            .wrapping_sub(instance.segment_length)
            .wrapping_sub(u32::from(position.index == 0))
    };

    let mut relative_position = u64::from(pseudo_rand);
    relative_position = (relative_position * relative_position) >> 32;
    relative_position = u64::from(reference_area_size.wrapping_sub(1))
        .wrapping_sub((u64::from(reference_area_size) * relative_position) >> 32);

    let mut start_position: u32 = 0;
    if position.pass != 0 {
        start_position = if position.slice == SYNC_POINTS - 1 {
            0
        } else {
            position
                .slice
                .wrapping_add(1)
                .wrapping_mul(instance.segment_length)
        };
    }

    ((u64::from(start_position).wrapping_add(relative_position)) % u64::from(instance.lane_length))
        as u32
}

// ---------------------------------------------------------------------------
// Pre-hashing and fill loop
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn initial_hash_into(
    algorithm: Algorithm,
    version: Version,
    params: &Params,
    pwd: &[u8],
    salt: &[u8],
    secret: &[u8],
    ad: &[u8],
    blockhash: &mut [u8; PREHASH_SEED_LENGTH],
) -> Result<(), Error> {
    #[inline]
    fn le32(len: usize) -> [u8; 4] {
        (len as u32).to_le_bytes()
    }

    let mut state = Blake2b::new(PREHASH_DIGEST_LENGTH)?;

    state.update(&params.lanes().to_le_bytes());
    state.update(&le32(params.tag_len_bytes()));
    state.update(&params.memory_kib().to_le_bytes());
    state.update(&params.passes().to_le_bytes());
    state.update(&version.as_u32().to_le_bytes());
    state.update(&algorithm.as_u32().to_le_bytes());

    state.update(&le32(pwd.len()));
    state.update(pwd);

    state.update(&le32(salt.len()));
    state.update(salt);

    state.update(&le32(secret.len()));
    state.update(secret);

    state.update(&le32(ad.len()));
    state.update(ad);

    state.finalize(&mut blockhash[..PREHASH_DIGEST_LENGTH])?;
    Ok(())
}

#[inline]
fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
}

/// Fill blocks 0 and 1 of every lane from `H0`. Returns `Ok(false)` if cancelled.
pub(super) fn fill_first_blocks(
    blockhash: &mut [u8; PREHASH_SEED_LENGTH],
    arena: &mut [Block],
    lanes: u32,
    lane_length: u32,
    cancel: Option<&AtomicBool>,
) -> Result<bool, Error> {
    let mut blockhash_bytes = [0u8; BLOCK_SIZE];

    let result = (|| {
        for lane in 0..lanes {
            if is_cancelled(cancel) {
                return Ok(false);
            }
            blockhash[PREHASH_DIGEST_LENGTH..PREHASH_DIGEST_LENGTH + 4]
                .copy_from_slice(&0u32.to_le_bytes());
            blockhash[PREHASH_DIGEST_LENGTH + 4..PREHASH_SEED_LENGTH]
                .copy_from_slice(&lane.to_le_bytes());
            blake2b_long(&mut blockhash_bytes, blockhash)?;

            let base = (lane as usize)
                .checked_mul(lane_length as usize)
                .ok_or(Error::IncorrectParameter)?;
            match arena.get_mut(base) {
                Some(block) => block.load_le(&blockhash_bytes),
                None => return Err(Error::IncorrectParameter),
            }

            blockhash[PREHASH_DIGEST_LENGTH..PREHASH_DIGEST_LENGTH + 4]
                .copy_from_slice(&1u32.to_le_bytes());
            blake2b_long(&mut blockhash_bytes, blockhash)?;

            let second = base.checked_add(1).ok_or(Error::IncorrectParameter)?;
            match arena.get_mut(second) {
                Some(block) => block.load_le(&blockhash_bytes),
                None => return Err(Error::IncorrectParameter),
            }
        }
        Ok(true)
    })();

    clear_internal_memory(&mut blockhash_bytes);
    result
}

/// Fill all memory blocks using an explicit [`Backend`] and optional KAT trace hook.
/// Returns `Ok(false)` if `cancel` became `true` at a slice/lane boundary (after joining any
/// helper threads).
///
/// # Safety
///
/// The CPU must support `backend` (`backend.is_available()`), `instance` must uphold
/// [`Instance::new`]'s contract, and no other thread may be filling this arena.
pub(super) unsafe fn fill_memory_blocks_traced(
    instance: &Instance,
    backend: Backend,
    mut trace: Option<PassTrace<'_>>,
    cancel: Option<&AtomicBool>,
) -> Result<bool, Error> {
    if instance.lanes == 0 {
        return Err(Error::IncorrectParameter);
    }

    let fill = super::fill_block::fill_segment_fn(backend);

    #[cfg(not(target_family = "wasm"))]
    if instance.threads > 1 && instance.lanes > 1 {
        // SAFETY: forwarded from caller.
        let completed = unsafe { fill_pooled(instance, fill, trace, cancel) };
        return Ok(completed);
    }

    for pass in 0..instance.passes {
        for slice in 0..SYNC_POINTS {
            // SAFETY: forwarded from caller.
            if !unsafe { fill_slice_st(instance, fill, pass, slice, cancel) } {
                return Ok(false);
            }
        }

        if let Some(callback) = trace.as_mut() {
            // SAFETY: `instance` points to `memory_len()` initialized blocks and no
            // mutable reference into the arena is live here.
            let blocks = unsafe {
                core::slice::from_raw_parts(
                    instance.memory_ptr().cast_const(),
                    instance.memory_len(),
                )
            };
            callback(pass, blocks);
        }
    }

    Ok(true)
}

unsafe fn fill_slice_st(
    instance: &Instance,
    fill: FillSegmentFn,
    pass: u32,
    slice: u32,
    cancel: Option<&AtomicBool>,
) -> bool {
    for lane in 0..instance.lanes {
        if is_cancelled(cancel) {
            return false;
        }
        let position = Position::new(pass, lane, slice, 0);
        // SAFETY: caller guarantees CPU support for `fill` and exclusive arena ownership.
        unsafe { fill(instance, position) };
    }
    true
}

// ---------------------------------------------------------------------------
// Parallel fill (single std::thread::scope + spin barrier across all sync points)
// ---------------------------------------------------------------------------

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy)]
struct SharedInstance<'a>(&'a Instance);

// SAFETY: At each sync point, workers claim pairwise distinct `lane` indices for the
// same `(pass, slice)`. Each lane writes only its own segment and never reads another
// lane's active segment; the atomic barrier establishes happens-before across slices.
#[cfg(not(target_family = "wasm"))]
unsafe impl Send for SharedInstance<'_> {}

#[cfg(not(target_family = "wasm"))]
struct FillSync {
    next_lane: core::sync::atomic::AtomicU32,
    arrived: core::sync::atomic::AtomicU32,
    generation: core::sync::atomic::AtomicU32,
    lost: core::sync::atomic::AtomicU32,
    stop: core::sync::atomic::AtomicBool,
    cancelled: core::sync::atomic::AtomicBool,
    helpers: u32,
}

#[cfg(not(target_family = "wasm"))]
const SPIN_LIMIT: u32 = 1024;

#[cfg(not(target_family = "wasm"))]
impl FillSync {
    #[inline]
    fn park_until(mut cond: impl FnMut() -> bool) {
        let mut spins = 0u32;
        while !cond() {
            if spins < SPIN_LIMIT {
                spins += 1;
                core::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }
    }
}

#[cfg(not(target_family = "wasm"))]
unsafe fn drain_lanes(
    shared: SharedInstance<'_>,
    sync: &FillSync,
    fill: FillSegmentFn,
    pass: u32,
    slice: u32,
    lanes: u32,
    cancel: Option<&AtomicBool>,
) {
    loop {
        if sync.cancelled.load(Ordering::Acquire) || is_cancelled(cancel) {
            sync.cancelled.store(true, Ordering::Release);
            return;
        }
        let lane = sync.next_lane.fetch_add(1, Ordering::Relaxed);
        if lane >= lanes {
            return;
        }
        // SAFETY: distinct lane index claimed atomically; see `SharedInstance`.
        unsafe { fill(shared.0, Position::new(pass, lane, slice, 0)) };
    }
}

#[cfg(not(target_family = "wasm"))]
unsafe fn fill_pooled(
    instance: &Instance,
    fill: FillSegmentFn,
    mut trace: Option<PassTrace<'_>>,
    cancel: Option<&AtomicBool>,
) -> bool {
    use core::sync::atomic::AtomicU32;

    if is_cancelled(cancel) {
        return false;
    }

    let lanes = instance.lanes;
    let passes = instance.passes;
    let workers = instance.threads.min(lanes);

    let shared = SharedInstance(instance);
    let sync = FillSync {
        next_lane: AtomicU32::new(0),
        arrived: AtomicU32::new(0),
        generation: AtomicU32::new(0),
        lost: AtomicU32::new(0),
        stop: AtomicBool::new(false),
        cancelled: AtomicBool::new(false),
        helpers: workers.saturating_sub(1),
    };
    let sync = &sync;
    let mut completed = true;

    std::thread::scope(|scope| {
        struct ReleaseHelpers<'a>(&'a FillSync);
        impl Drop for ReleaseHelpers<'_> {
            fn drop(&mut self) {
                self.0.stop.store(true, Ordering::Relaxed);
                self.0.generation.fetch_add(1, Ordering::Release);
            }
        }
        let _release = ReleaseHelpers(sync);

        let mut spawned = 0u32;

        for _ in 1..workers {
            let handle = std::thread::Builder::new().spawn_scoped(scope, move || {
                struct Bail<'a>(&'a AtomicU32, bool);
                impl Drop for Bail<'_> {
                    fn drop(&mut self) {
                        if self.1 {
                            self.0.fetch_add(1, Ordering::Release);
                        }
                    }
                }
                let mut bail = Bail(&sync.lost, true);

                let mut generation = 0u32;
                'outer: for pass in 0..passes {
                    for slice in 0..SYNC_POINTS {
                        // SAFETY: forwarded from `fill_pooled` and `SharedInstance`.
                        unsafe { drain_lanes(shared, sync, fill, pass, slice, lanes, cancel) };

                        sync.arrived.fetch_add(1, Ordering::Release);
                        generation += 1;
                        FillSync::park_until(|| {
                            sync.generation.load(Ordering::Acquire) == generation
                                || sync.stop.load(Ordering::Relaxed)
                        });
                        if sync.stop.load(Ordering::Relaxed) {
                            break 'outer;
                        }
                    }
                }
                bail.1 = false;
            });
            if handle.is_ok() {
                spawned += 1;
            }
        }

        sync.lost
            .fetch_add(sync.helpers - spawned, Ordering::Relaxed);

        let mut generation = 0u32;
        'outer: for pass in 0..passes {
            for slice in 0..SYNC_POINTS {
                // SAFETY: forwarded from `fill_pooled` and `SharedInstance`.
                unsafe { drain_lanes(shared, sync, fill, pass, slice, lanes, cancel) };

                FillSync::park_until(|| {
                    sync.arrived.load(Ordering::Acquire) + sync.lost.load(Ordering::Acquire)
                        >= sync.helpers
                });
                let cancelled_now = sync.cancelled.load(Ordering::Acquire) || is_cancelled(cancel);
                if cancelled_now || sync.lost.load(Ordering::Relaxed) > sync.helpers - spawned {
                    if cancelled_now {
                        sync.cancelled.store(true, Ordering::Release);
                        completed = false;
                    }
                    sync.stop.store(true, Ordering::Relaxed);
                    sync.generation.fetch_add(1, Ordering::Release);
                    break 'outer;
                }

                if slice == SYNC_POINTS - 1
                    && let Some(callback) = trace.as_mut()
                {
                    // SAFETY: all helpers are parked at the barrier with no live `&mut Block`.
                    let blocks = unsafe {
                        core::slice::from_raw_parts(
                            instance.memory_ptr().cast_const(),
                            instance.memory_len(),
                        )
                    };
                    callback(pass, blocks);
                }

                sync.next_lane.store(0, Ordering::Relaxed);
                sync.arrived.store(0, Ordering::Relaxed);
                generation += 1;
                sync.generation.store(generation, Ordering::Release);
            }
        }
    });

    completed
}

// ---------------------------------------------------------------------------
// finalize and constant_time_eq
// ---------------------------------------------------------------------------

/// XOR the final block of every lane and hash it with `blake2b_long` into `out`.
pub(super) fn finalize(instance: &Instance, out: &mut [u8]) -> Result<(), Error> {
    let lane_length = instance.lane_length as usize;
    if lane_length == 0 || instance.lanes == 0 {
        return Err(Error::IncorrectParameter);
    }

    // SAFETY: `fill_memory_blocks_traced` has completed and no `&mut Block` is live.
    let blocks = unsafe {
        core::slice::from_raw_parts(instance.memory_ptr().cast_const(), instance.memory_len())
    };

    let Some(&last_of_lane_0) = blocks.get(lane_length - 1) else {
        return Err(Error::IncorrectParameter);
    };
    let mut blockhash = last_of_lane_0;

    for lane in 1..instance.lanes {
        let index = (lane as usize)
            .checked_mul(lane_length)
            .and_then(|base| base.checked_add(lane_length - 1))
            .ok_or(Error::IncorrectParameter)?;
        match blocks.get(index) {
            Some(block) => blockhash.xor_with(block),
            None => return Err(Error::IncorrectParameter),
        }
    }

    let mut blockhash_bytes = blockhash.to_le_bytes();
    let result = blake2b_long(out, &blockhash_bytes);

    clear_internal_memory_u64(&mut blockhash.0);
    clear_internal_memory(&mut blockhash_bytes);

    result
}

/// Constant-time byte comparison.
#[must_use]
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        d |= x ^ y;
    }
    let d = core::hint::black_box(d);
    let verdict = (1i32 & ((i32::from(d) - 1) >> 8)) - 1;
    verdict == 0
}

// ---------------------------------------------------------------------------
// Public API: Argon2 and Hasher
// ---------------------------------------------------------------------------

/// A configured Argon2 key derivation instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Argon2 {
    algorithm: Algorithm,
    version: Version,
    params: Params,
}

impl Argon2 {
    /// Build a hasher from validated [`Params`].
    #[inline]
    #[must_use]
    pub const fn new(algorithm: Algorithm, version: Version, params: Params) -> Argon2 {
        Argon2 {
            algorithm,
            version,
            params,
        }
    }

    /// The configured algorithm.
    #[inline]
    #[must_use]
    pub const fn algorithm(&self) -> Algorithm {
        self.algorithm
    }

    /// The configured version.
    #[inline]
    #[must_use]
    pub const fn version(&self) -> Version {
        self.version
    }

    /// The configured parameters.
    #[inline]
    #[must_use]
    pub const fn params(&self) -> &Params {
        &self.params
    }

    /// Build a [`Hasher`] that reuses its block arena across calls.
    #[inline]
    #[must_use]
    pub fn hasher(&self) -> Hasher {
        Hasher {
            argon2: *self,
            workspace: Workspace::new(),
        }
    }

    /// Derive a raw tag into `out` (`out.len()` must equal `params.tag_len_bytes()`).
    pub fn hash_into(&self, pwd: &[u8], salt: &[u8], out: &mut [u8]) -> Result<(), Error> {
        self.hash_into_with_ad(pwd, salt, &[], &[], out)
    }

    /// Derive a raw tag into `out`, with optional secret key and associated data.
    pub fn hash_into_with_ad(
        &self,
        pwd: &[u8],
        salt: &[u8],
        secret: &[u8],
        ad: &[u8],
        out: &mut [u8],
    ) -> Result<(), Error> {
        // SAFETY: `fill_block::backend()` only returns an executable backend.
        unsafe {
            hash_inner(
                super::fill_block::backend(),
                self.algorithm,
                self.version,
                &self.params,
                pwd,
                salt,
                secret,
                ad,
                out,
            )
        }
    }

    /// Derive a raw tag with secret and associated data while polling `cancel` at segment and
    /// slice boundaries.
    ///
    /// Returns `Ok(true)` if the derivation completed and wrote `out`, or `Ok(false)` if
    /// `cancel` became `true` (after joining any helper threads and securely wiping the arena).
    pub fn hash_into_with_ad_cancellable(
        &self,
        pwd: &[u8],
        salt: &[u8],
        secret: &[u8],
        ad: &[u8],
        out: &mut [u8],
        cancel: &AtomicBool,
    ) -> Result<bool, Error> {
        // SAFETY: `fill_block::backend()` only returns a backend executable on this CPU.
        unsafe {
            hash_owned(
                super::fill_block::backend(),
                self.algorithm,
                self.version,
                &self.params,
                pwd,
                salt,
                secret,
                ad,
                out,
                None,
                None,
                Some(cancel),
            )
        }
    }

    /// Derive a raw tag into a newly allocated `Vec<u8>`.
    pub fn hash(&self, pwd: &[u8], salt: &[u8]) -> Result<Vec<u8>, Error> {
        self.hash_with_ad(pwd, salt, &[], &[])
    }

    /// Derive a raw tag with secret and associated data into a newly allocated `Vec<u8>`.
    pub fn hash_with_ad(
        &self,
        pwd: &[u8],
        salt: &[u8],
        secret: &[u8],
        ad: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let mut out = try_zeroed_vec(self.params.tag_len_bytes())?;
        self.hash_into_with_ad(pwd, salt, secret, ad, &mut out)?;
        Ok(out)
    }

    /// Recompute the tag and compare with `expected` in constant time.
    pub fn verify(&self, pwd: &[u8], salt: &[u8], expected: &[u8]) -> Result<(), Error> {
        self.verify_with_ad(pwd, salt, &[], &[], expected)
    }

    /// Recompute the tag with secret and associated data and compare in constant time.
    pub fn verify_with_ad(
        &self,
        pwd: &[u8],
        salt: &[u8],
        secret: &[u8],
        ad: &[u8],
        expected: &[u8],
    ) -> Result<(), Error> {
        let mut computed = try_zeroed_vec(self.params.tag_len_bytes())?;
        let result = self.hash_into_with_ad(pwd, salt, secret, ad, &mut computed);
        let matched = result.is_ok() && constant_time_eq(&computed, expected);
        clear_internal_memory(&mut computed);

        result?;
        if matched {
            Ok(())
        } else {
            Err(Error::VerifyMismatch)
        }
    }
}

/// An [`Argon2`] configuration paired with a reusable `Workspace` block arena.
pub struct Hasher {
    argon2: Argon2,
    workspace: Workspace,
}

impl Hasher {
    /// Current configuration.
    #[inline]
    #[must_use]
    pub const fn argon2(&self) -> &Argon2 {
        &self.argon2
    }

    /// Replace the configuration while keeping the parked workspace arena.
    #[inline]
    pub fn set_argon2(&mut self, argon2: Argon2) {
        self.argon2 = argon2;
    }

    /// Pre-allocate the arena for `self.argon2()`.
    pub fn reserve(&mut self) -> Result<(), Error> {
        self.workspace
            .reserve(self.argon2.params.memory_blocks() as usize)
    }

    /// Blocks currently parked in the workspace.
    #[inline]
    #[must_use]
    pub fn reserved_blocks(&self) -> usize {
        self.workspace.capacity()
    }

    /// Release any parked workspace arena.
    #[inline]
    pub fn clear(&mut self) {
        self.workspace.clear();
    }

    /// Derive a raw tag into `out`, reusing the workspace arena.
    pub fn hash_into(&mut self, pwd: &[u8], salt: &[u8], out: &mut [u8]) -> Result<(), Error> {
        self.hash_into_with_ad(pwd, salt, &[], &[], out)
    }

    /// Derive a raw tag with secret and associated data into `out`, reusing the workspace arena.
    pub fn hash_into_with_ad(
        &mut self,
        pwd: &[u8],
        salt: &[u8],
        secret: &[u8],
        ad: &[u8],
        out: &mut [u8],
    ) -> Result<(), Error> {
        let argon2 = self.argon2;
        // SAFETY: `fill_block::backend()` only returns an executable backend.
        unsafe {
            hash_in_workspace(
                &mut self.workspace,
                super::fill_block::backend(),
                argon2.algorithm,
                argon2.version,
                &argon2.params,
                pwd,
                salt,
                secret,
                ad,
                out,
                None,
                None,
                None,
            )
        }
        .map(|_| ())
    }

    /// Derive a raw tag into a `Vec<u8>`, reusing the workspace arena.
    pub fn hash(&mut self, pwd: &[u8], salt: &[u8]) -> Result<Vec<u8>, Error> {
        self.hash_with_ad(pwd, salt, &[], &[])
    }

    /// Derive a raw tag with secret and associated data into a `Vec<u8>`, reusing the workspace arena.
    pub fn hash_with_ad(
        &mut self,
        pwd: &[u8],
        salt: &[u8],
        secret: &[u8],
        ad: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let mut out = try_zeroed_vec(self.argon2.params.tag_len_bytes())?;
        self.hash_into_with_ad(pwd, salt, secret, ad, &mut out)?;
        Ok(out)
    }

    /// Verify a raw tag in constant time, reusing the workspace arena.
    pub fn verify(&mut self, pwd: &[u8], salt: &[u8], expected: &[u8]) -> Result<(), Error> {
        self.verify_with_ad(pwd, salt, &[], &[], expected)
    }

    /// Verify a raw tag with secret and associated data in constant time.
    pub fn verify_with_ad(
        &mut self,
        pwd: &[u8],
        salt: &[u8],
        secret: &[u8],
        ad: &[u8],
        expected: &[u8],
    ) -> Result<(), Error> {
        let mut computed = try_zeroed_vec(self.argon2.params.tag_len_bytes())?;
        let result = self.hash_into_with_ad(pwd, salt, secret, ad, &mut computed);
        let matched = result.is_ok() && constant_time_eq(&computed, expected);
        clear_internal_memory(&mut computed);

        result?;
        if matched {
            Ok(())
        } else {
            Err(Error::VerifyMismatch)
        }
    }
}

impl core::fmt::Debug for Hasher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Hasher")
            .field("argon2", &self.argon2)
            .field("reserved_blocks", &self.reserved_blocks())
            .finish()
    }
}

fn try_zeroed_vec(len: usize) -> Result<Vec<u8>, Error> {
    let mut v = Vec::new();
    v.try_reserve(len)
        .map_err(|_| Error::MemoryAllocationError)?;
    v.resize(len, 0);
    Ok(v)
}

#[allow(clippy::too_many_arguments)]
unsafe fn hash_inner(
    backend: Backend,
    algorithm: Algorithm,
    version: Version,
    params: &Params,
    pwd: &[u8],
    salt: &[u8],
    secret: &[u8],
    ad: &[u8],
    out: &mut [u8],
) -> Result<(), Error> {
    // SAFETY: forwarded from caller.
    unsafe {
        hash_owned(
            backend, algorithm, version, params, pwd, salt, secret, ad, out, None, None, None,
        )
    }
    .map(|_| ())
}

#[allow(clippy::too_many_arguments)]
unsafe fn hash_owned(
    backend: Backend,
    algorithm: Algorithm,
    version: Version,
    params: &Params,
    pwd: &[u8],
    salt: &[u8],
    secret: &[u8],
    ad: &[u8],
    out: &mut [u8],
    trace: Option<PassTrace<'_>>,
    h0_out: Option<&mut [u8; PREHASH_DIGEST_LENGTH]>,
    cancel: Option<&AtomicBool>,
) -> Result<bool, Error> {
    let memory_blocks = validate_and_size(params, pwd, salt, secret, ad, out)?;
    if is_cancelled(cancel) {
        return Ok(false);
    }
    let mut arena = Arena::new(memory_blocks)?;

    // SAFETY: `backend` forwarded from caller; `arena` sized from `params`.
    unsafe {
        hash_in_arena(
            &mut arena, backend, algorithm, version, params, pwd, salt, secret, ad, out, trace,
            h0_out, cancel,
        )
    }
}

/// Run Argon2 with an explicit [`Backend`], bypassing runtime detection.
///
/// # Safety
///
/// `backend` must be executable on this CPU (`backend.is_available()`).
#[allow(clippy::too_many_arguments)]
pub unsafe fn hash_with_backend(
    backend: Backend,
    algorithm: Algorithm,
    version: Version,
    params: &Params,
    pwd: &[u8],
    salt: &[u8],
    secret: &[u8],
    ad: &[u8],
    out: &mut [u8],
) -> Result<(), Error> {
    // SAFETY: forwarded from caller.
    unsafe {
        hash_inner(
            backend, algorithm, version, params, pwd, salt, secret, ad, out,
        )
    }
}

fn validate_and_size(
    params: &Params,
    pwd: &[u8],
    salt: &[u8],
    secret: &[u8],
    ad: &[u8],
    out: &[u8],
) -> Result<usize, Error> {
    params.validate_for(pwd.len(), salt.len(), secret.len(), ad.len())?;
    if out.len() != params.tag_len_bytes() {
        return Err(Error::OutPtrMismatch);
    }
    Ok(params.memory_layout().0 as usize)
}

#[allow(clippy::too_many_arguments)]
unsafe fn hash_in_arena(
    arena: &mut Arena,
    backend: Backend,
    algorithm: Algorithm,
    version: Version,
    params: &Params,
    pwd: &[u8],
    salt: &[u8],
    secret: &[u8],
    ad: &[u8],
    out: &mut [u8],
    trace: Option<PassTrace<'_>>,
    h0_out: Option<&mut [u8; PREHASH_DIGEST_LENGTH]>,
    cancel: Option<&AtomicBool>,
) -> Result<bool, Error> {
    let (memory_blocks, _segment_length, lane_length) = params.memory_layout();
    if arena.len() != memory_blocks as usize {
        return Err(Error::MemoryAllocationError);
    }
    if is_cancelled(cancel) {
        return Ok(false);
    }

    arena.set_workers(params.effective_threads());

    let mut blockhash = [0u8; PREHASH_SEED_LENGTH];
    if let Err(error) = initial_hash_into(
        algorithm,
        version,
        params,
        pwd,
        salt,
        secret,
        ad,
        &mut blockhash,
    ) {
        clear_internal_memory(&mut blockhash);
        return Err(error);
    }
    if let Some(h0) = h0_out {
        h0.copy_from_slice(&blockhash[..PREHASH_DIGEST_LENGTH]);
    }

    let fill_first = fill_first_blocks(
        &mut blockhash,
        arena.as_mut_slice(),
        params.lanes(),
        lane_length,
        cancel,
    );
    clear_internal_memory(&mut blockhash);
    if !fill_first? {
        return Ok(false);
    }

    // SAFETY: `arena` owns `arena.len() == memory_blocks` initialized 64-byte-aligned blocks
    // and outlives `instance`.
    let instance =
        unsafe { Instance::new(arena.as_mut_ptr(), arena.len(), algorithm, version, params) };

    // SAFETY: `backend` forwarded from caller; `instance` has exclusive arena ownership.
    if !unsafe { fill_memory_blocks_traced(&instance, backend, trace, cancel) }? {
        return Ok(false);
    }

    if is_cancelled(cancel) {
        return Ok(false);
    }

    finalize(&instance, out)?;
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
unsafe fn hash_in_workspace(
    workspace: &mut Workspace,
    backend: Backend,
    algorithm: Algorithm,
    version: Version,
    params: &Params,
    pwd: &[u8],
    salt: &[u8],
    secret: &[u8],
    ad: &[u8],
    out: &mut [u8],
    trace: Option<PassTrace<'_>>,
    h0_out: Option<&mut [u8; PREHASH_DIGEST_LENGTH]>,
    cancel: Option<&AtomicBool>,
) -> Result<bool, Error> {
    let memory_blocks = validate_and_size(params, pwd, salt, secret, ad, out)?;
    let mut arena = workspace.acquire(memory_blocks)?;

    // SAFETY: `backend` forwarded from caller; `arena` sized from `params`.
    unsafe {
        hash_in_arena(
            &mut arena, backend, algorithm, version, params, pwd, salt, secret, ad, out, trace,
            h0_out, cancel,
        )
    }
}
