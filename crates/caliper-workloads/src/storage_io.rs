use crate::memory::splitmix64;
use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::hint::black_box;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Required sector / page alignment for Windows `FILE_FLAG_NO_BUFFERING` Direct I/O.
pub const SECTOR_ALIGN: usize = 4096;

/// Magic constant embedded in every 4 KiB block header (`"CALIPER1"`).
pub const BLOCK_MAGIC: u64 = 0x4341_4C49_5045_5231;

const WORDS_PER_4K_BLOCK: usize = SECTOR_ALIGN / std::mem::size_of::<u64>();
const HEADER_WORDS: usize = 4;
const MAX_LATENCY_SAMPLES_PER_SLOT: usize = 2048;
const MAX_WRITTEN_SAMPLES_PER_SLOT: usize = 8;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Sector-aligned (4096-byte) RAII heap buffer for Windows unbuffered Direct I/O.
pub struct AlignedBuffer {
    ptr: NonNull<u8>,
    len: usize,
    layout: Layout,
}

// SAFETY: `AlignedBuffer` exclusively owns its heap allocation, identical to `Box<[u8]>`.
unsafe impl Send for AlignedBuffer {}
// SAFETY: Shared references only allow immutable slice access.
unsafe impl Sync for AlignedBuffer {}

impl AlignedBuffer {
    /// Allocates a zeroed buffer aligned to `SECTOR_ALIGN` (4096 bytes).
    /// `len` must be a non-zero multiple of `SECTOR_ALIGN`.
    pub fn new(len: usize) -> io::Result<Self> {
        if len == 0 || !len.is_multiple_of(SECTOR_ALIGN) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("AlignedBuffer length {len} must be a non-zero multiple of {SECTOR_ALIGN}"),
            ));
        }
        let layout = Layout::from_size_align(len, SECTOR_ALIGN).map_err(|e| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("invalid layout: {e}"))
        })?;
        // SAFETY: `layout` has non-zero size and power-of-two alignment `SECTOR_ALIGN`.
        let raw = unsafe { alloc_zeroed(layout) };
        let ptr = NonNull::new(raw).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::OutOfMemory,
                format!("failed to allocate {len}-byte 4096-aligned buffer"),
            )
        })?;
        Ok(Self { ptr, len, layout })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.ptr.as_ptr()
    }

    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.ptr.as_ptr()
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `ptr` is valid, aligned, and initialized for `len` bytes for the lifetime of `self`.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `ptr` is uniquely owned, valid, aligned, and initialized for `len` bytes.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for AlignedBuffer {
    fn drop(&mut self) {
        // SAFETY: `ptr` was allocated by `alloc_zeroed` with the exact same `layout`.
        unsafe {
            dealloc(self.ptr.as_ptr(), self.layout);
        }
    }
}

/// Latency distribution summary in microseconds.
#[derive(Debug, Clone, Copy, Default)]
pub struct LatencyStats {
    pub avg_us: f64,
    pub p50_us: f64,
    pub p90_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
    pub p999_us: f64,
}

/// Computes latency statistics from samples stored in tenths of a microsecond (100 ns ticks).
pub fn compute_latency_stats(samples_tenths_us: &mut [u32]) -> LatencyStats {
    if samples_tenths_us.is_empty() {
        return LatencyStats::default();
    }
    samples_tenths_us.sort_unstable();
    let sum: u128 = samples_tenths_us.iter().map(|&v| u128::from(v)).sum();
    let avg_us = (sum as f64 / samples_tenths_us.len() as f64) * 0.1;

    LatencyStats {
        avg_us,
        p50_us: percentile_tenths_us(samples_tenths_us, 0.50),
        p90_us: percentile_tenths_us(samples_tenths_us, 0.90),
        p95_us: percentile_tenths_us(samples_tenths_us, 0.95),
        p99_us: percentile_tenths_us(samples_tenths_us, 0.99),
        p999_us: percentile_tenths_us(samples_tenths_us, 0.999),
    }
}

fn percentile_tenths_us(sorted: &[u32], p: f64) -> f64 {
    let n = sorted.len();
    let idx = ((n as f64 - 1.0) * p).round().clamp(0.0, (n - 1) as f64) as usize;
    f64::from(sorted[idx]) * 0.1
}

#[inline]
fn duration_to_tenths_us(d: Duration) -> u32 {
    (d.as_nanos() / 100).min(u128::from(u32::MAX)) as u32
}

/// Parameters controlling a single I/O measurement phase on a `DirectIoFile`.
#[derive(Debug, Clone)]
pub struct IoRunParams {
    pub block_size: usize,
    pub queue_depth: usize,
    pub threads: usize,
    pub min_ops: u64,
    pub max_ops: u64,
    pub target_duration: Duration,
    /// Percentage of operations that are reads (`100` = read-only, `0` = write-only, `70` = 70R/30W).
    pub read_ratio_pct: u8,
    pub read_seed: u64,
    pub write_seed: u64,
    pub sequential: bool,
    /// When `true`, verifies all 4096 bytes of every read block inline (ideal for 4 KiB ops).
    /// When `false`, verifies all 4 KiB block headers inline (zero DMA bandwidth distortion for 1 MiB).
    pub full_inline_verify: bool,
}

/// Aggregated statistics from a completed Direct I/O phase.
#[derive(Debug, Clone)]
pub struct IoPhaseStats {
    pub ops: u64,
    pub read_ops: u64,
    pub write_ops: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub elapsed_s: f64,
    pub read_latency: LatencyStats,
    pub write_latency: LatencyStats,
    pub verification_ok: bool,
    pub failed_detail: Option<String>,
    pub digest: u64,
    /// Sampled `(block_idx, seed)` pairs written during this phase for post-write full readback verification.
    pub written_samples: Vec<(u64, u64)>,
}

impl IoPhaseStats {
    pub fn read_mb_s(&self) -> f64 {
        (self.read_bytes as f64) / self.elapsed_s.max(1e-9) / 1e6
    }

    pub fn write_mb_s(&self) -> f64 {
        (self.write_bytes as f64) / self.elapsed_s.max(1e-9) / 1e6
    }

    pub fn total_mb_s(&self) -> f64 {
        ((self.read_bytes + self.write_bytes) as f64) / self.elapsed_s.max(1e-9) / 1e6
    }

    pub fn read_iops(&self) -> f64 {
        (self.read_ops as f64) / self.elapsed_s.max(1e-9)
    }

    pub fn write_iops(&self) -> f64 {
        (self.write_ops as f64) / self.elapsed_s.max(1e-9)
    }

    pub fn total_iops(&self) -> f64 {
        (self.ops as f64) / self.elapsed_s.max(1e-9)
    }
}

/// Returns the I/O backend mode label reported in `WorkloadResult.attributes["io_mode"]`.
pub fn io_mode_label() -> &'static str {
    platform::IO_MODE
}

/// Derives a deterministic seed for block generation `generation` (`0` returns `base_seed` unchanged).
#[inline]
pub fn seed_for_generation(base_seed: u64, generation: u16) -> u64 {
    if generation == 0 {
        base_seed
    } else {
        splitmix64(base_seed ^ (u64::from(generation).wrapping_mul(0x9E37_79B9_7F4A_7C15)))
    }
}

#[inline]
fn header_magic_word(seed: u64, block_idx: u64) -> u64 {
    BLOCK_MAGIC ^ splitmix64(seed ^ block_idx.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

#[inline]
fn finalize_payload_tag(a0: u64, a1: u64, a2: u64, a3: u64, seed: u64, block_idx: u64) -> u64 {
    let mix = a0
        ^ a1.rotate_left(17)
        ^ a2.rotate_left(31)
        ^ a3.rotate_left(47)
        ^ seed
        ^ block_idx.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    splitmix64(mix)
}

#[inline]
fn write_u64_le(block: &mut [u8], word_idx: usize, value: u64) {
    let offset = word_idx * 8;
    block[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

#[inline]
fn read_u64_le(block: &[u8], word_idx: usize) -> u64 {
    let offset = word_idx * 8;
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&block[offset..offset + 8]);
    u64::from_le_bytes(bytes)
}

/// Fills a single 4 KiB block with a deterministic incompressible SplitMix64 stream
/// and embeds `(magic, seed, block_idx, payload_tag)` in the first 32 bytes.
pub fn fill_block_4k(block: &mut [u8], seed: u64, block_idx: u64) {
    debug_assert_eq!(block.len(), SECTOR_ALIGN);
    let mut state = splitmix64(
        seed.wrapping_add(0xD1B5_4A32_D192_ED03) ^ block_idx.wrapping_mul(0xBF58_476D_1CE4_E5B9),
    );

    let mut a0 = 0x243F_6A88_85A3_08D3_u64;
    let mut a1 = 0x1319_8A2E_0370_7344_u64;
    let mut a2 = 0xA409_3822_299F_31D0_u64;
    let mut a3 = 0x082E_FA98_EC4E_6C89_u64;

    // 508 payload u64 words (4..512), divisible by 4.
    let mut w = HEADER_WORDS;
    while w < WORDS_PER_4K_BLOCK {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let v0 = splitmix64(state);
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let v1 = splitmix64(state);
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let v2 = splitmix64(state);
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let v3 = splitmix64(state);

        write_u64_le(block, w, v0);
        write_u64_le(block, w + 1, v1);
        write_u64_le(block, w + 2, v2);
        write_u64_le(block, w + 3, v3);

        a0 = a0.wrapping_add(v0).rotate_left(7);
        a1 = (a1 ^ v1).wrapping_mul(0x94D0_49BB_1331_11EB);
        a2 = a2.wrapping_add(v2).rotate_left(13);
        a3 = (a3 ^ v3).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        w += 4;
    }

    let tag = finalize_payload_tag(a0, a1, a2, a3, seed, block_idx);
    write_u64_le(block, 0, header_magic_word(seed, block_idx));
    write_u64_le(block, 1, seed);
    write_u64_le(block, 2, block_idx);
    write_u64_le(block, 3, tag);
}

/// Fills a sector-aligned multi-block buffer with consecutive deterministic 4 KiB blocks.
pub fn fill_buffer_blocks(buf: &mut [u8], seed: u64, start_block_idx: u64) {
    debug_assert!(buf.len().is_multiple_of(SECTOR_ALIGN));
    for (idx, chunk) in buf.as_chunks_mut::<SECTOR_ALIGN>().0.iter_mut().enumerate() {
        fill_block_4k(chunk, seed, start_block_idx + idx as u64);
    }
}

/// Verifies the 32-byte deterministic header `(magic, seed, block_idx)` of a 4 KiB block.
/// Returns `Some(payload_tag)` if valid, or `None` on mismatch.
pub fn verify_block_header_4k(
    block: &[u8],
    expected_seed: u64,
    expected_block_idx: u64,
) -> Option<u64> {
    if block.len() != SECTOR_ALIGN {
        return None;
    }
    let w0 = read_u64_le(block, 0);
    let w1 = read_u64_le(block, 1);
    let w2 = read_u64_le(block, 2);
    let w3 = read_u64_le(block, 3);
    if w0 == header_magic_word(expected_seed, expected_block_idx)
        && w1 == expected_seed
        && w2 == expected_block_idx
    {
        Some(w3)
    } else {
        None
    }
}

/// Verifies both the 32-byte header and the full 4064-byte payload tag of a 4 KiB block.
/// Detects any single-bit corruption anywhere in the 4096-byte block.
pub fn verify_block_full_4k(
    block: &[u8],
    expected_seed: u64,
    expected_block_idx: u64,
) -> Option<u64> {
    let expected_tag = verify_block_header_4k(block, expected_seed, expected_block_idx)?;

    let mut a0 = 0x243F_6A88_85A3_08D3_u64;
    let mut a1 = 0x1319_8A2E_0370_7344_u64;
    let mut a2 = 0xA409_3822_299F_31D0_u64;
    let mut a3 = 0x082E_FA98_EC4E_6C89_u64;

    let mut w = HEADER_WORDS;
    while w < WORDS_PER_4K_BLOCK {
        let v0 = read_u64_le(block, w);
        let v1 = read_u64_le(block, w + 1);
        let v2 = read_u64_le(block, w + 2);
        let v3 = read_u64_le(block, w + 3);

        a0 = a0.wrapping_add(v0).rotate_left(7);
        a1 = (a1 ^ v1).wrapping_mul(0x94D0_49BB_1331_11EB);
        a2 = a2.wrapping_add(v2).rotate_left(13);
        a3 = (a3 ^ v3).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        w += 4;
    }

    let computed = finalize_payload_tag(a0, a1, a2, a3, expected_seed, expected_block_idx);
    if computed == expected_tag {
        Some(computed)
    } else {
        None
    }
}

/// Verifies headers of every 4 KiB block inside a sector-aligned buffer.
/// Returns `Ok(folded_digest)` or `Err(bad_block_idx)`.
pub fn verify_buffer_headers(
    buf: &[u8],
    expected_seed: u64,
    start_block_idx: u64,
) -> Result<u64, u64> {
    let mut digest = 0u64;
    for (idx, chunk) in buf.as_chunks::<SECTOR_ALIGN>().0.iter().enumerate() {
        let block_idx = start_block_idx + idx as u64;
        let tag = verify_block_header_4k(chunk, expected_seed, block_idx).ok_or(block_idx)?;
        digest ^= tag.rotate_left((idx as u32) & 63);
    }
    Ok(black_box(digest))
}

/// Performs full 4096-byte integrity verification of every 4 KiB block in `buf`.
pub fn verify_buffer_full(
    buf: &[u8],
    expected_seed: u64,
    start_block_idx: u64,
) -> Result<u64, u64> {
    let mut digest = 0u64;
    for (idx, chunk) in buf.as_chunks::<SECTOR_ALIGN>().0.iter().enumerate() {
        let block_idx = start_block_idx + idx as u64;
        let tag = verify_block_full_4k(chunk, expected_seed, block_idx).ok_or(block_idx)?;
        digest ^= tag.rotate_left((idx as u32) & 63);
    }
    Ok(black_box(digest))
}

fn generate_unique_temp_path(dir: &Path) -> PathBuf {
    let pid = std::process::id();
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u64, |d| d.as_nanos() as u64);
    let rand = splitmix64(nanos ^ (u64::from(pid) << 32) ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    dir.join(format!("caliper-dio-{pid}-{seq:04x}-{rand:016x}.tmp"))
}

/// RAII temporary benchmark file using unbuffered Windows Direct I/O + IOCP (or portable fallback).
pub struct DirectIoFile {
    inner: platform::PlatformDirectFile,
}

impl DirectIoFile {
    /// Creates a unique temporary file of `file_size` bytes inside `dir`.
    /// On Windows, opens with `FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH |
    /// FILE_FLAG_OVERLAPPED | FILE_FLAG_DELETE_ON_CLOSE` and binds an IOCP.
    pub fn create(dir: &Path, file_size: u64) -> io::Result<Self> {
        if file_size == 0 || !file_size.is_multiple_of(SECTOR_ALIGN as u64) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("file_size {file_size} must be a non-zero multiple of {SECTOR_ALIGN}"),
            ));
        }
        std::fs::create_dir_all(dir)?;
        let path = generate_unique_temp_path(dir);
        let inner = platform::PlatformDirectFile::create(path, file_size)?;
        Ok(Self { inner })
    }

    pub fn path(&self) -> &Path {
        self.inner.path()
    }

    pub fn file_size(&self) -> u64 {
        self.inner.file_size()
    }

    pub fn total_4k_blocks(&self) -> u64 {
        self.inner.file_size() / SECTOR_ALIGN as u64
    }

    /// Prefills the entire file with deterministic incompressible SplitMix64 4 KiB blocks.
    pub fn prefill(&self, seed: u64) -> io::Result<()> {
        let chunk_bytes = (1024 * 1024).min(self.file_size() as usize);
        let chunks = self.file_size() / chunk_bytes as u64;
        let qd = 4usize.min(chunks.max(1) as usize);
        let params = IoRunParams {
            block_size: chunk_bytes,
            queue_depth: qd,
            threads: 1,
            min_ops: chunks,
            max_ops: chunks,
            target_duration: Duration::ZERO,
            read_ratio_pct: 0,
            read_seed: seed,
            write_seed: seed,
            sequential: true,
            full_inline_verify: false,
        };
        let stats = self.execute_io(&params)?;
        if stats.write_bytes != self.file_size() {
            return Err(io::Error::other(format!(
                "prefill incomplete: wrote {} of {} bytes",
                stats.write_bytes,
                self.file_size()
            )));
        }
        self.inner.flush()?;
        Ok(())
    }

    /// Executes a read, write, or mixed read/write Direct I/O phase.
    pub fn execute_io(&self, params: &IoRunParams) -> io::Result<IoPhaseStats> {
        if params.block_size == 0
            || !params.block_size.is_multiple_of(SECTOR_ALIGN)
            || !self.file_size().is_multiple_of(params.block_size as u64)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "block_size {} must be a multiple of {SECTOR_ALIGN} and divide file_size {}",
                    params.block_size,
                    self.file_size()
                ),
            ));
        }
        self.inner.execute_io(params)
    }

    /// Reads a single sector-aligned region starting at 4 KiB block `block_idx`.
    pub fn read_block_raw(&self, block_idx: u64, buf: &mut AlignedBuffer) -> io::Result<()> {
        let offset = block_idx * SECTOR_ALIGN as u64;
        self.inner.read_exact_at(offset, buf)
    }

    /// Writes a single sector-aligned region starting at 4 KiB block `block_idx`.
    pub fn write_block_raw(&self, block_idx: u64, buf: &AlignedBuffer) -> io::Result<()> {
        let offset = block_idx * SECTOR_ALIGN as u64;
        self.inner.write_exact_at(offset, buf)
    }

    /// Reads back each `(block_idx, expected_seed)` 4 KiB block via Direct I/O and performs
    /// full 4096-byte payload + header verification.
    pub fn verify_written_samples(
        &self,
        samples: &[(u64, u64)],
    ) -> io::Result<Result<u64, String>> {
        let mut buf = AlignedBuffer::new(SECTOR_ALIGN)?;
        let mut digest = 0u64;
        for (idx, &(block_idx, expected_seed)) in samples.iter().enumerate() {
            self.read_block_raw(block_idx, &mut buf)?;
            match verify_block_full_4k(buf.as_slice(), expected_seed, block_idx) {
                Some(tag) => digest ^= tag.rotate_left((idx as u32) & 63),
                None => {
                    return Ok(Err(format!(
                        "readback mismatch at block={block_idx} seed={expected_seed:#018x}"
                    )));
                }
            }
        }
        Ok(Ok(black_box(digest)))
    }
}

fn record_latency_sample(samples: &mut Vec<u32>, op_count: u64, tenths_us: u32) {
    if samples.len() < MAX_LATENCY_SAMPLES_PER_SLOT {
        samples.push(tenths_us);
    } else {
        // Deterministic reservoir replacement so long runs cover the full time window.
        let slot = (splitmix64(op_count) as usize) % MAX_LATENCY_SAMPLES_PER_SLOT;
        samples[slot] = tenths_us;
    }
}

fn record_written_sample(samples: &mut Vec<(u64, u64)>, block_idx: u64, seed: u64) {
    if let Some(existing) = samples.iter_mut().find(|(b, _)| *b == block_idx) {
        existing.1 = seed;
        return;
    }
    if samples.len() < MAX_WRITTEN_SAMPLES_PER_SLOT {
        samples.push((block_idx, seed));
    } else {
        let idx = (splitmix64(block_idx ^ seed) as usize) % MAX_WRITTEN_SAMPLES_PER_SLOT;
        samples[idx] = (block_idx, seed);
    }
}

#[cfg(windows)]
mod platform {
    use super::{
        AlignedBuffer, IoPhaseStats, IoRunParams, SECTOR_ALIGN, compute_latency_stats,
        duration_to_tenths_us, fill_buffer_blocks, record_latency_sample, record_written_sample,
        seed_for_generation, verify_buffer_full, verify_buffer_headers,
    };
    use crate::memory::splitmix64;
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::thread;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_BEGIN, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING,
        FILE_FLAG_OVERLAPPED, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FlushFileBuffers, ReadFile, SetEndOfFile, SetFilePointerEx, WriteFile,
    };
    use windows_sys::Win32::System::IO::{
        CancelIoEx, CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED,
        PostQueuedCompletionStatus,
    };
    use windows_sys::Win32::System::Threading::INFINITE;

    pub const IO_MODE: &str = "win32_direct_io";
    const SHUTDOWN_KEY: usize = usize::MAX;

    pub struct PlatformDirectFile {
        handle: HANDLE,
        iocp: HANDLE,
        path: PathBuf,
        file_size: u64,
    }

    // SAFETY: Overlapped Win32 file handles and IOCP handles are explicitly designed for
    // concurrent multi-threaded access using per-operation `OVERLAPPED` structures.
    unsafe impl Send for PlatformDirectFile {}
    unsafe impl Sync for PlatformDirectFile {}

    impl PlatformDirectFile {
        pub fn create(path: PathBuf, file_size: u64) -> io::Result<Self> {
            let wide: Vec<u16> = OsStr::new(&path)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();

            let flags = FILE_FLAG_NO_BUFFERING
                | FILE_FLAG_WRITE_THROUGH
                | FILE_FLAG_OVERLAPPED
                | FILE_FLAG_DELETE_ON_CLOSE;

            // SAFETY: `wide` is a valid null-terminated UTF-16 path.
            let handle = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    ptr::null(),
                    CREATE_NEW,
                    flags,
                    ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }

            if let Err(err) = preallocate_extent(handle, file_size) {
                // SAFETY: `handle` is valid; closing triggers `FILE_FLAG_DELETE_ON_CLOSE`.
                unsafe { CloseHandle(handle) };
                let _ = std::fs::remove_file(&path);
                return Err(err);
            }

            // SAFETY: Associates `handle` with a new IOCP owned by this `PlatformDirectFile`.
            let iocp = unsafe { CreateIoCompletionPort(handle, ptr::null_mut(), 0, 0) };
            if iocp.is_null() {
                let err = io::Error::last_os_error();
                // SAFETY: `handle` is valid; closing triggers `FILE_FLAG_DELETE_ON_CLOSE`.
                unsafe { CloseHandle(handle) };
                let _ = std::fs::remove_file(&path);
                return Err(err);
            }

            Ok(Self {
                handle,
                iocp,
                path,
                file_size,
            })
        }

        pub fn path(&self) -> &Path {
            &self.path
        }

        pub fn file_size(&self) -> u64 {
            self.file_size
        }

        pub fn flush(&self) -> io::Result<()> {
            // SAFETY: `self.handle` is a valid open file handle.
            let ok = unsafe { FlushFileBuffers(self.handle) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn read_exact_at(&self, offset: u64, buf: &mut AlignedBuffer) -> io::Result<()> {
            self.single_sync_io(offset, buf.as_mut_ptr(), buf.len(), false)
        }

        pub fn write_exact_at(&self, offset: u64, buf: &AlignedBuffer) -> io::Result<()> {
            self.single_sync_io(offset, buf.as_ptr() as *mut u8, buf.len(), true)
        }

        fn single_sync_io(
            &self,
            offset: u64,
            ptr_buf: *mut u8,
            len: usize,
            is_write: bool,
        ) -> io::Result<()> {
            let len_u32 = u32::try_from(len)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "transfer too large"))?;
            let mut ov = Box::new(zeroed_overlapped(offset));
            let ov_ptr: *mut OVERLAPPED = &mut *ov;

            let ok = if is_write {
                // SAFETY: `self.handle` is valid, `ptr_buf` is 4096-aligned for `len_u32` bytes,
                // and `ov` remains pinned until `GetQueuedCompletionStatus` returns it.
                unsafe { WriteFile(self.handle, ptr_buf, len_u32, ptr::null_mut(), ov_ptr) }
            } else {
                // SAFETY: Same invariants as above for read destination buffer.
                unsafe { ReadFile(self.handle, ptr_buf, len_u32, ptr::null_mut(), ov_ptr) }
            };

            if ok == 0 {
                // SAFETY: Reading thread-local Win32 error code immediately after failed call.
                let err_code = unsafe { GetLastError() };
                if err_code != ERROR_IO_PENDING {
                    return Err(io::Error::from_raw_os_error(err_code as i32));
                }
            }

            let mut transferred: u32 = 0;
            let mut key: usize = 0;
            let mut completed_ov: *mut OVERLAPPED = ptr::null_mut();
            // SAFETY: Waits for the single pending overlapped operation to complete on `self.iocp`.
            let wait_ok = unsafe {
                GetQueuedCompletionStatus(
                    self.iocp,
                    &mut transferred,
                    &mut key,
                    &mut completed_ov,
                    INFINITE,
                )
            };
            if wait_ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if transferred != len_u32 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("short direct I/O transfer: {transferred} of {len_u32} bytes"),
                ));
            }
            Ok(())
        }

        pub fn execute_io(&self, params: &IoRunParams) -> io::Result<IoPhaseStats> {
            let total_chunks = self.file_size / params.block_size as u64;
            let blocks_per_chunk = (params.block_size / SECTOR_ALIGN) as u64;
            let threads = params.threads.max(1);
            let requested_slots = threads.saturating_mul(params.queue_depth.max(1));
            let total_slots = requested_slots.min(total_chunks.max(1) as usize).max(1);
            let active_threads = threads.min(total_slots);

            let mut slots = build_io_slots(total_slots, total_chunks, params)?;
            let shared = SharedIocpState {
                handle: self.handle,
                iocp: self.iocp,
                threads: active_threads,
                total_chunks,
                total_slots,
                blocks_per_chunk,
                params: params.clone(),
                start_time: Instant::now(),
                ops_issued: AtomicU64::new(0),
                next_seq_chunk: AtomicU64::new(0),
                active_slots: AtomicUsize::new(total_slots),
                os_in_flight: AtomicUsize::new(0),
                stop_flag: AtomicBool::new(false),
                first_error: Mutex::new(None),
            };

            // Declared AFTER `slots` so Drop cancels & drains all in-flight I/Os before `slots` frees.
            let _flight_guard = IocpFlightGuard { shared: &shared };
            let base_ptr = slots.as_mut_ptr();
            // SAFETY: `slots` is a fixed-size `Box<[IoSlot]>` that never reallocates, and
            // indices `0..total_slots` are strictly in-bounds and mutually disjoint.
            let slot_ptrs: Vec<SlotPtr> = (0..total_slots)
                .map(|i| SlotPtr(unsafe { base_ptr.add(i) }))
                .collect();

            thread::scope(|scope| {
                let mut cursor = 0usize;
                for t in 0..active_threads {
                    let remaining_slots = total_slots - cursor;
                    let remaining_threads = active_threads - t;
                    let count = remaining_slots.div_ceil(remaining_threads);
                    let my_slots = &slot_ptrs[cursor..cursor + count];
                    cursor += count;
                    let shared_ref = &shared;
                    scope.spawn(move || {
                        run_iocp_worker(shared_ref, my_slots);
                    });
                }
            });

            let elapsed_s = shared.start_time.elapsed().as_secs_f64().max(1e-9);
            drop(_flight_guard);
            if let Some(err) = shared.first_error.into_inner().ok().and_then(|e| e) {
                return Err(err);
            }

            Ok(aggregate_slot_stats(
                &mut slots,
                params.block_size,
                elapsed_s,
            ))
        }
    }

    impl Drop for PlatformDirectFile {
        fn drop(&mut self) {
            // SAFETY: Handles were validated at creation and closed exactly once here.
            unsafe {
                if !self.iocp.is_null() {
                    CloseHandle(self.iocp);
                }
                if self.handle != INVALID_HANDLE_VALUE {
                    CloseHandle(self.handle);
                }
            }
            // Fallback removal (normal path already deleted by `FILE_FLAG_DELETE_ON_CLOSE`).
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn preallocate_extent(handle: HANDLE, file_size: u64) -> io::Result<()> {
        let size_i64 = i64::try_from(file_size)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "file size overflow"))?;
        // SAFETY: `handle` is valid and `size_i64` is non-negative.
        let moved = unsafe { SetFilePointerEx(handle, size_i64, ptr::null_mut(), FILE_BEGIN) };
        if moved == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Sets logical EOF at `file_size` to reduce filesystem fragmentation.
        let eof_ok = unsafe { SetEndOfFile(handle) };
        if eof_ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn zeroed_overlapped(offset: u64) -> OVERLAPPED {
        // SAFETY: `OVERLAPPED` is a plain Win32 C struct where all-zero is a valid initial state.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.Anonymous.Anonymous.Offset = (offset & 0xFFFF_FFFF) as u32;
        ov.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
        ov
    }

    #[repr(C)]
    struct IoSlot {
        overlapped: OVERLAPPED,
        slot_id: usize,
        buf: AlignedBuffer,
        rng: u64,
        stripe_len: usize,
        local_gens: Vec<u16>,
        submitted_at: Instant,
        current_chunk: u64,
        current_local_idx: usize,
        current_is_write: bool,
        current_seed: u64,
        current_next_gen: u16,
        read_ops: u64,
        write_ops: u64,
        read_latencies: Vec<u32>,
        write_latencies: Vec<u32>,
        verification_ok: bool,
        failed_detail: Option<String>,
        digest: u64,
        written_samples: Vec<(u64, u64)>,
    }

    #[derive(Clone, Copy)]
    struct SlotPtr(*mut IoSlot);

    // SAFETY: Each `IoSlot` is exclusively owned by either the OS kernel while in-flight
    // or the single thread that either initiates it or dequeues its unique `OVERLAPPED` pointer.
    unsafe impl Send for SlotPtr {}
    unsafe impl Sync for SlotPtr {}

    struct SharedIocpState {
        handle: HANDLE,
        iocp: HANDLE,
        threads: usize,
        total_chunks: u64,
        total_slots: usize,
        blocks_per_chunk: u64,
        params: IoRunParams,
        start_time: Instant,
        ops_issued: AtomicU64,
        next_seq_chunk: AtomicU64,
        active_slots: AtomicUsize,
        os_in_flight: AtomicUsize,
        stop_flag: AtomicBool,
        first_error: Mutex<Option<io::Error>>,
    }

    // SAFETY: Contains Win32 `HANDLE`s safe for concurrent overlapped I/O and atomic/mutex state.
    unsafe impl Sync for SharedIocpState {}

    struct IocpFlightGuard<'a> {
        shared: &'a SharedIocpState,
    }

    impl Drop for IocpFlightGuard<'_> {
        fn drop(&mut self) {
            if self.shared.os_in_flight.load(Ordering::Acquire) == 0 {
                return;
            }
            // SAFETY: Cancels all pending overlapped operations on `handle` before freeing slots.
            unsafe {
                CancelIoEx(self.shared.handle, ptr::null());
            }
            while self.shared.os_in_flight.load(Ordering::Acquire) > 0 {
                let mut bytes: u32 = 0;
                let mut key: usize = 0;
                let mut ov_ptr: *mut OVERLAPPED = ptr::null_mut();
                // SAFETY: Drains cancelled completion packets so the kernel holds no slot pointers.
                let ok = unsafe {
                    GetQueuedCompletionStatus(
                        self.shared.iocp,
                        &mut bytes,
                        &mut key,
                        &mut ov_ptr,
                        1000,
                    )
                };
                if !ov_ptr.is_null() {
                    self.shared.os_in_flight.fetch_sub(1, Ordering::AcqRel);
                } else if ok == 0 {
                    break;
                }
            }
        }
    }

    struct WorkerPanicGuard<'a> {
        shared: &'a SharedIocpState,
    }

    impl Drop for WorkerPanicGuard<'_> {
        fn drop(&mut self) {
            if thread::panicking() {
                self.shared.stop_flag.store(true, Ordering::Release);
                // SAFETY: Cancels pending I/O and wakes sibling workers so `thread::scope` exits.
                unsafe {
                    CancelIoEx(self.shared.handle, ptr::null());
                }
                post_shutdown(self.shared);
            }
        }
    }

    fn build_io_slots(
        total_slots: usize,
        total_chunks: u64,
        params: &IoRunParams,
    ) -> io::Result<Box<[IoSlot]>> {
        let is_mixed = params.read_ratio_pct > 0 && params.read_ratio_pct < 100;
        let mut slots = Vec::with_capacity(total_slots);
        for s in 0..total_slots {
            let stripe_len = stripe_count_for_slot(total_chunks, total_slots, s);
            let local_gens = if is_mixed {
                vec![0u16; stripe_len]
            } else {
                Vec::new()
            };
            let rng = splitmix64(
                params.read_seed
                    ^ params.write_seed.rotate_left(19)
                    ^ ((s as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)),
            );
            slots.push(IoSlot {
                overlapped: zeroed_overlapped(0),
                slot_id: s,
                buf: AlignedBuffer::new(params.block_size)?,
                rng,
                stripe_len,
                local_gens,
                submitted_at: Instant::now(),
                current_chunk: 0,
                current_local_idx: 0,
                current_is_write: false,
                current_seed: params.read_seed,
                current_next_gen: 0,
                read_ops: 0,
                write_ops: 0,
                read_latencies: Vec::new(),
                write_latencies: Vec::new(),
                verification_ok: true,
                failed_detail: None,
                digest: 0,
                written_samples: Vec::new(),
            });
        }
        Ok(slots.into_boxed_slice())
    }

    fn stripe_count_for_slot(total_chunks: u64, total_slots: usize, slot_id: usize) -> usize {
        let base = (total_chunks / total_slots as u64) as usize;
        let rem = (total_chunks % total_slots as u64) as usize;
        base + usize::from(slot_id < rem)
    }

    fn run_iocp_worker(shared: &SharedIocpState, initial_slots: &[SlotPtr]) {
        let _panic_guard = WorkerPanicGuard { shared };

        for &slot_ptr in initial_slots {
            if claim_next_op(shared) {
                // SAFETY: Each `slot_ptr` in `initial_slots` belongs exclusively to this worker.
                let slot = unsafe { &mut *slot_ptr.0 };
                if let Err(err) = submit_slot(shared, slot) {
                    record_error(shared, err);
                    retire_slot(shared);
                }
            } else {
                retire_slot(shared);
            }
        }

        loop {
            let mut bytes: u32 = 0;
            let mut key: usize = 0;
            let mut ov_ptr: *mut OVERLAPPED = ptr::null_mut();
            // SAFETY: Waits for any completion or shutdown sentinel on `shared.iocp`.
            let ok = unsafe {
                GetQueuedCompletionStatus(shared.iocp, &mut bytes, &mut key, &mut ov_ptr, INFINITE)
            };

            if ok != 0 && key == SHUTDOWN_KEY && ov_ptr.is_null() {
                break;
            }
            if ov_ptr.is_null() {
                if ok == 0 {
                    record_error(shared, io::Error::last_os_error());
                }
                break;
            }

            shared.os_in_flight.fetch_sub(1, Ordering::AcqRel);
            // SAFETY: `IoSlot` is `#[repr(C)]` with `overlapped` at offset 0, and the OS
            // returns each in-flight `OVERLAPPED` pointer exactly once.
            let slot = unsafe { &mut *(ov_ptr as *mut IoSlot) };

            if ok == 0 {
                record_error(shared, io::Error::last_os_error());
                retire_slot(shared);
                continue;
            }

            complete_slot(shared, slot, bytes);

            if claim_next_op(shared) {
                if let Err(err) = submit_slot(shared, slot) {
                    record_error(shared, err);
                    retire_slot(shared);
                }
            } else {
                retire_slot(shared);
            }
        }
    }

    fn claim_next_op(shared: &SharedIocpState) -> bool {
        if shared.stop_flag.load(Ordering::Relaxed) {
            return false;
        }
        let cur = shared.ops_issued.load(Ordering::Relaxed);
        if cur >= shared.params.max_ops {
            return false;
        }
        if cur >= shared.params.min_ops
            && shared.start_time.elapsed() >= shared.params.target_duration
        {
            return false;
        }
        let prev = shared.ops_issued.fetch_add(1, Ordering::Relaxed);
        prev < shared.params.max_ops
    }

    fn prepare_slot_op(shared: &SharedIocpState, slot: &mut IoSlot) {
        let is_write = match shared.params.read_ratio_pct {
            100 => false,
            0 => true,
            pct => {
                slot.rng = splitmix64(slot.rng);
                (slot.rng % 100) >= u64::from(pct)
            }
        };

        let (chunk_idx, local_idx) = if shared.params.sequential {
            let seq = shared.next_seq_chunk.fetch_add(1, Ordering::Relaxed);
            (seq % shared.total_chunks, 0usize)
        } else {
            slot.rng = splitmix64(slot.rng);
            let local = (slot.rng as usize) % slot.stripe_len.max(1);
            let chunk = slot.slot_id as u64 + (local as u64) * (shared.total_slots as u64);
            (chunk, local)
        };

        slot.current_chunk = chunk_idx;
        slot.current_local_idx = local_idx;
        slot.current_is_write = is_write;

        let start_block = chunk_idx * shared.blocks_per_chunk;
        if !slot.local_gens.is_empty() {
            let cur_gen = slot.local_gens[local_idx];
            if is_write {
                let next_gen = cur_gen.wrapping_add(1).max(1);
                let seed = seed_for_generation(shared.params.read_seed, next_gen);
                slot.current_seed = seed;
                slot.current_next_gen = next_gen;
                fill_buffer_blocks(slot.buf.as_mut_slice(), seed, start_block);
            } else {
                slot.current_seed = seed_for_generation(shared.params.read_seed, cur_gen);
                slot.current_next_gen = cur_gen;
            }
        } else if is_write {
            slot.current_seed = shared.params.write_seed;
            fill_buffer_blocks(
                slot.buf.as_mut_slice(),
                shared.params.write_seed,
                start_block,
            );
        } else {
            slot.current_seed = shared.params.read_seed;
        }
    }

    fn submit_slot(shared: &SharedIocpState, slot: &mut IoSlot) -> io::Result<()> {
        prepare_slot_op(shared, slot);
        let offset = slot.current_chunk * shared.params.block_size as u64;
        let len_u32 = shared.params.block_size as u32;
        slot.overlapped = zeroed_overlapped(offset);
        slot.submitted_at = Instant::now();

        shared.os_in_flight.fetch_add(1, Ordering::AcqRel);
        let ov_ptr: *mut OVERLAPPED = &mut slot.overlapped;

        let ok = if slot.current_is_write {
            // SAFETY: `slot.buf` is 4096-aligned and `slot` stays pinned until IOCP completes it.
            unsafe {
                WriteFile(
                    shared.handle,
                    slot.buf.as_ptr(),
                    len_u32,
                    ptr::null_mut(),
                    ov_ptr,
                )
            }
        } else {
            // SAFETY: Same invariants for read destination buffer.
            unsafe {
                ReadFile(
                    shared.handle,
                    slot.buf.as_mut_ptr(),
                    len_u32,
                    ptr::null_mut(),
                    ov_ptr,
                )
            }
        };

        if ok == 0 {
            // SAFETY: Immediate read of Win32 error code on failed I/O submission.
            let code = unsafe { GetLastError() };
            if code != ERROR_IO_PENDING {
                shared.os_in_flight.fetch_sub(1, Ordering::AcqRel);
                return Err(io::Error::from_raw_os_error(code as i32));
            }
        }
        Ok(())
    }

    fn complete_slot(shared: &SharedIocpState, slot: &mut IoSlot, bytes_transferred: u32) {
        let lat_tenths_us = duration_to_tenths_us(slot.submitted_at.elapsed());
        if bytes_transferred as usize != shared.params.block_size {
            slot.verification_ok = false;
            if slot.failed_detail.is_none() {
                slot.failed_detail = Some(format!(
                    "short transfer: got {bytes_transferred}, expected {}",
                    shared.params.block_size
                ));
            }
            return;
        }

        let start_block = slot.current_chunk * shared.blocks_per_chunk;
        if slot.current_is_write {
            slot.write_ops += 1;
            record_latency_sample(&mut slot.write_latencies, slot.write_ops, lat_tenths_us);
            if !slot.local_gens.is_empty() {
                slot.local_gens[slot.current_local_idx] = slot.current_next_gen;
            }
            record_written_sample(&mut slot.written_samples, start_block, slot.current_seed);
        } else {
            slot.read_ops += 1;
            record_latency_sample(&mut slot.read_latencies, slot.read_ops, lat_tenths_us);
            let verify_res = if shared.params.full_inline_verify {
                verify_buffer_full(slot.buf.as_slice(), slot.current_seed, start_block)
            } else {
                verify_buffer_headers(slot.buf.as_slice(), slot.current_seed, start_block)
            };
            match verify_res {
                Ok(tag) => {
                    slot.digest ^= tag.rotate_left((slot.read_ops as u32) & 63);
                }
                Err(bad_block) => {
                    slot.verification_ok = false;
                    if slot.failed_detail.is_none() {
                        slot.failed_detail = Some(format!(
                            "block={bad_block} seed={:#018x} mismatch",
                            slot.current_seed
                        ));
                    }
                }
            }
        }
    }

    fn retire_slot(shared: &SharedIocpState) {
        if shared.active_slots.fetch_sub(1, Ordering::AcqRel) == 1 {
            post_shutdown(shared);
        }
    }

    fn post_shutdown(shared: &SharedIocpState) {
        for _ in 0..shared.threads {
            // SAFETY: Posts a sentinel completion packet to wake each waiting IOCP worker.
            unsafe {
                PostQueuedCompletionStatus(shared.iocp, 0, SHUTDOWN_KEY, ptr::null_mut());
            }
        }
    }

    fn record_error(shared: &SharedIocpState, err: io::Error) {
        shared.stop_flag.store(true, Ordering::Release);
        if let Ok(mut guard) = shared.first_error.lock()
            && guard.is_none()
        {
            *guard = Some(err);
        }
    }

    fn aggregate_slot_stats(
        slots: &mut [IoSlot],
        block_size: usize,
        elapsed_s: f64,
    ) -> IoPhaseStats {
        let mut read_ops = 0u64;
        let mut write_ops = 0u64;
        let mut read_lats = Vec::new();
        let mut write_lats = Vec::new();
        let mut verification_ok = true;
        let mut failed_detail = None;
        let mut digest = 0u64;
        let mut written_samples = Vec::new();

        for slot in slots.iter_mut() {
            read_ops += slot.read_ops;
            write_ops += slot.write_ops;
            read_lats.extend_from_slice(&slot.read_latencies);
            write_lats.extend_from_slice(&slot.write_latencies);
            if !slot.verification_ok {
                verification_ok = false;
                if failed_detail.is_none() {
                    failed_detail = slot.failed_detail.take();
                }
            }
            digest ^= slot.digest;
            written_samples.extend_from_slice(&slot.written_samples);
        }

        IoPhaseStats {
            ops: read_ops + write_ops,
            read_ops,
            write_ops,
            read_bytes: read_ops * block_size as u64,
            write_bytes: write_ops * block_size as u64,
            elapsed_s,
            read_latency: compute_latency_stats(&mut read_lats),
            write_latency: compute_latency_stats(&mut write_lats),
            verification_ok,
            failed_detail,
            digest,
            written_samples,
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{
        AlignedBuffer, IoPhaseStats, IoRunParams, SECTOR_ALIGN, compute_latency_stats,
        duration_to_tenths_us, fill_buffer_blocks, record_latency_sample, record_written_sample,
        seed_for_generation, verify_buffer_full, verify_buffer_headers,
    };
    use crate::memory::splitmix64;
    use std::fs::{File, OpenOptions};
    use std::io::{self, Read, Seek, SeekFrom, Write};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::Instant;

    pub const IO_MODE: &str = "portable_file_io";

    pub struct PlatformDirectFile {
        file: Mutex<File>,
        path: PathBuf,
        file_size: u64,
    }

    impl PlatformDirectFile {
        pub fn create(path: PathBuf, file_size: u64) -> io::Result<Self> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)?;
            if let Err(err) = file.set_len(file_size) {
                drop(file);
                let _ = std::fs::remove_file(&path);
                return Err(err);
            }
            Ok(Self {
                file: Mutex::new(file),
                path,
                file_size,
            })
        }

        pub fn path(&self) -> &Path {
            &self.path
        }

        pub fn file_size(&self) -> u64 {
            self.file_size
        }

        pub fn flush(&self) -> io::Result<()> {
            let file = self
                .file
                .lock()
                .map_err(|_| io::Error::other("file mutex poisoned"))?;
            file.sync_all()
        }

        pub fn read_exact_at(&self, offset: u64, buf: &mut AlignedBuffer) -> io::Result<()> {
            let mut file = self
                .file
                .lock()
                .map_err(|_| io::Error::other("file mutex poisoned"))?;
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(buf.as_mut_slice())
        }

        pub fn write_exact_at(&self, offset: u64, buf: &AlignedBuffer) -> io::Result<()> {
            let mut file = self
                .file
                .lock()
                .map_err(|_| io::Error::other("file mutex poisoned"))?;
            file.seek(SeekFrom::Start(offset))?;
            file.write_all(buf.as_slice())
        }

        pub fn execute_io(&self, params: &IoRunParams) -> io::Result<IoPhaseStats> {
            let total_chunks = self.file_size / params.block_size as u64;
            let blocks_per_chunk = (params.block_size / SECTOR_ALIGN) as u64;
            let is_mixed = params.read_ratio_pct > 0 && params.read_ratio_pct < 100;
            let mut gens = if is_mixed {
                vec![0u16; total_chunks as usize]
            } else {
                Vec::new()
            };
            let mut buf = AlignedBuffer::new(params.block_size)?;
            let mut rng = splitmix64(params.read_seed ^ params.write_seed.rotate_left(17));
            let mut read_ops = 0u64;
            let mut write_ops = 0u64;
            let mut read_lats = Vec::new();
            let mut write_lats = Vec::new();
            let mut verification_ok = true;
            let mut failed_detail = None;
            let mut digest = 0u64;
            let mut written_samples = Vec::new();

            let started = Instant::now();
            let mut ops_done = 0u64;
            while ops_done < params.max_ops {
                if ops_done >= params.min_ops && started.elapsed() >= params.target_duration {
                    break;
                }
                let is_write = match params.read_ratio_pct {
                    100 => false,
                    0 => true,
                    pct => {
                        rng = splitmix64(rng);
                        (rng % 100) >= u64::from(pct)
                    }
                };
                let chunk = if params.sequential {
                    ops_done % total_chunks
                } else {
                    rng = splitmix64(rng);
                    rng % total_chunks
                };
                let offset = chunk * params.block_size as u64;
                let start_block = chunk * blocks_per_chunk;

                let op_start = Instant::now();
                if is_write {
                    let seed = if is_mixed {
                        let next_gen = gens[chunk as usize].wrapping_add(1).max(1);
                        gens[chunk as usize] = next_gen;
                        seed_for_generation(params.read_seed, next_gen)
                    } else {
                        params.write_seed
                    };
                    fill_buffer_blocks(buf.as_mut_slice(), seed, start_block);
                    self.write_exact_at(offset, &buf)?;
                    write_ops += 1;
                    record_latency_sample(
                        &mut write_lats,
                        write_ops,
                        duration_to_tenths_us(op_start.elapsed()),
                    );
                    record_written_sample(&mut written_samples, start_block, seed);
                } else {
                    let expected_seed = if is_mixed {
                        seed_for_generation(params.read_seed, gens[chunk as usize])
                    } else {
                        params.read_seed
                    };
                    self.read_exact_at(offset, &mut buf)?;
                    read_ops += 1;
                    record_latency_sample(
                        &mut read_lats,
                        read_ops,
                        duration_to_tenths_us(op_start.elapsed()),
                    );
                    let vres = if params.full_inline_verify {
                        verify_buffer_full(buf.as_slice(), expected_seed, start_block)
                    } else {
                        verify_buffer_headers(buf.as_slice(), expected_seed, start_block)
                    };
                    match vres {
                        Ok(tag) => digest ^= tag.rotate_left((read_ops as u32) & 63),
                        Err(bad) => {
                            verification_ok = false;
                            if failed_detail.is_none() {
                                failed_detail = Some(format!("block={bad} mismatch"));
                            }
                        }
                    }
                }
                ops_done += 1;
            }

            let elapsed_s = started.elapsed().as_secs_f64().max(1e-9);
            Ok(IoPhaseStats {
                ops: read_ops + write_ops,
                read_ops,
                write_ops,
                read_bytes: read_ops * params.block_size as u64,
                write_bytes: write_ops * params.block_size as u64,
                elapsed_s,
                read_latency: compute_latency_stats(&mut read_lats),
                write_latency: compute_latency_stats(&mut write_lats),
                verification_ok,
                failed_detail,
                digest,
                written_samples,
            })
        }
    }

    impl Drop for PlatformDirectFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Mutex;

    fn unique_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "caliper-dio-unit-{tag}-{}-{:x}",
            std::process::id(),
            TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    fn count_tmp_files(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"))
                    .count()
            })
            .unwrap_or(0)
    }

    #[test]
    fn aligned_buffer_enforces_4096_byte_alignment_and_rejects_unaligned_lengths() {
        for &size in &[4096usize, 65_536, 1024 * 1024] {
            let mut buf = AlignedBuffer::new(size).expect("aligned allocation");
            assert_eq!(buf.len(), size);
            assert!(!buf.is_empty());
            assert_eq!(
                (buf.as_ptr() as usize) % SECTOR_ALIGN,
                0,
                "buffer for size {size} not 4096-byte aligned"
            );
            assert_eq!((buf.as_mut_ptr() as usize) % SECTOR_ALIGN, 0);
            buf.as_mut_slice()[0] = 0xAB;
            buf.as_mut_slice()[size - 1] = 0xCD;
            assert_eq!(buf.as_slice()[0], 0xAB);
            assert_eq!(buf.as_slice()[size - 1], 0xCD);
        }

        assert!(AlignedBuffer::new(0).is_err());
        assert!(AlignedBuffer::new(512).is_err());
        assert!(AlignedBuffer::new(4097).is_err());
    }

    #[test]
    fn deterministic_block_codec_is_high_entropy_and_detects_single_bit_tampering() {
        let seed = 0x1234_5678_9ABC_DEF0;
        let mut blk_a = AlignedBuffer::new(SECTOR_ALIGN).expect("blk a");
        let mut blk_b = AlignedBuffer::new(SECTOR_ALIGN).expect("blk b");

        fill_block_4k(blk_a.as_mut_slice(), seed, 42);
        fill_block_4k(blk_b.as_mut_slice(), seed, 42);
        assert_eq!(blk_a.as_slice(), blk_b.as_slice());

        // Different block index yields completely distinct bytes (anti-dedup).
        fill_block_4k(blk_b.as_mut_slice(), seed, 43);
        assert_ne!(blk_a.as_slice(), blk_b.as_slice());

        // Verify incompressible entropy: nearly all 256 byte values appear in a 4 KiB block.
        let mut seen = [false; 256];
        for &b in blk_a.as_slice() {
            seen[usize::from(b)] = true;
        }
        let distinct = seen.iter().filter(|&&v| v).count();
        assert!(
            distinct >= 240,
            "expected high-entropy incompressible block, got only {distinct} distinct byte values"
        );

        assert!(verify_block_full_4k(blk_a.as_slice(), seed, 42).is_some());
        assert!(verify_block_full_4k(blk_a.as_slice(), seed, 43).is_none());
        assert!(verify_block_full_4k(blk_a.as_slice(), seed ^ 1, 42).is_none());

        // Flip 1 bit in the middle of the payload -> full verification MUST fail.
        blk_a.as_mut_slice()[2048] ^= 0x01;
        assert!(verify_block_full_4k(blk_a.as_slice(), seed, 42).is_none());

        // Flip 1 bit in header -> header verification MUST fail.
        blk_b.as_mut_slice()[8] ^= 0x80;
        assert!(verify_block_header_4k(blk_b.as_slice(), seed, 43).is_none());
    }

    #[test]
    fn direct_io_iocp_roundtrip_read_write_mixed_and_tamper_detection() {
        let dir = unique_test_dir("roundtrip");
        let file_size = 4 * 1024 * 1024; // 4 MiB unit test file
        let prefill_seed = 0x55AA_33CC_11EE_7799;
        let write_seed = prefill_seed ^ 0xA5A5_5A5A_1357_9BDF;

        let path_copy: PathBuf;
        {
            let file = DirectIoFile::create(&dir, file_size).expect("create DirectIoFile");
            path_copy = file.path().to_path_buf();
            assert!(path_copy.exists());

            file.prefill(prefill_seed).expect("prefill 4 MiB");

            // 1) Sequential 1 MiB Q4T1 read.
            let seq_read = file
                .execute_io(&IoRunParams {
                    block_size: 1024 * 1024,
                    queue_depth: 4,
                    threads: 1,
                    min_ops: 4,
                    max_ops: 4,
                    target_duration: Duration::ZERO,
                    read_ratio_pct: 100,
                    read_seed: prefill_seed,
                    write_seed,
                    sequential: true,
                    full_inline_verify: false,
                })
                .expect("seq read");
            assert_eq!(seq_read.read_bytes, file_size);
            assert!(seq_read.verification_ok);
            assert!(seq_read.read_mb_s() > 0.0);

            // 2) Random 4 KiB Q8T4 write + post-write readback verification.
            let rnd_write = file
                .execute_io(&IoRunParams {
                    block_size: SECTOR_ALIGN,
                    queue_depth: 8,
                    threads: 4,
                    min_ops: 256,
                    max_ops: 256,
                    target_duration: Duration::ZERO,
                    read_ratio_pct: 0,
                    read_seed: prefill_seed,
                    write_seed,
                    sequential: false,
                    full_inline_verify: true,
                })
                .expect("rnd write");
            assert_eq!(rnd_write.write_ops, 256);
            assert!(!rnd_write.written_samples.is_empty());
            assert!(
                file.verify_written_samples(&rnd_write.written_samples)
                    .expect("readback io")
                    .is_ok()
            );

            // 3) Mixed 70R/30W Q4T2 after fresh prefill.
            file.prefill(prefill_seed).expect("prefill for mixed");
            let mixed = file
                .execute_io(&IoRunParams {
                    block_size: SECTOR_ALIGN,
                    queue_depth: 4,
                    threads: 2,
                    min_ops: 200,
                    max_ops: 200,
                    target_duration: Duration::ZERO,
                    read_ratio_pct: 70,
                    read_seed: prefill_seed,
                    write_seed,
                    sequential: false,
                    full_inline_verify: true,
                })
                .expect("mixed 70/30");
            assert_eq!(mixed.ops, 200);
            assert!(mixed.read_ops > 0 && mixed.write_ops > 0);
            assert!(
                mixed.verification_ok,
                "mixed failed: {:?}",
                mixed.failed_detail
            );
            assert!(
                file.verify_written_samples(&mixed.written_samples)
                    .expect("mixed readback io")
                    .is_ok()
            );

            // 4) Deliberately tamper block 5 on disk and confirm verification catches it.
            let mut tampered = AlignedBuffer::new(SECTOR_ALIGN).expect("tamper buf");
            file.read_block_raw(5, &mut tampered).expect("read block 5");
            tampered.as_mut_slice()[1024] ^= 0xFF;
            file.write_block_raw(5, &tampered)
                .expect("write tampered block 5");
            let verify_tampered = file
                .verify_written_samples(&[(5, prefill_seed)])
                .expect("verify tampered io");
            assert!(
                verify_tampered.is_err(),
                "expected tampered block on disk to fail verification"
            );
        }

        // RAII Drop + FILE_FLAG_DELETE_ON_CLOSE must leave zero .tmp files.
        assert!(!path_copy.exists(), "temp file leaked after normal drop");
        assert_eq!(count_tmp_files(&dir), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn direct_io_file_leaves_zero_temp_files_after_panic_unwind() {
        let dir = unique_test_dir("panic-cleanup");
        let leaked_path = Mutex::new(None::<PathBuf>);

        let panic_res = catch_unwind(AssertUnwindSafe(|| {
            let file = DirectIoFile::create(&dir, 4 * 1024 * 1024).expect("create file");
            *leaked_path.lock().unwrap() = Some(file.path().to_path_buf());
            file.prefill(0xDEAD_BEEF_CAFE_BABE).expect("prefill");
            panic!("simulated mid-benchmark panic");
        }));

        assert!(panic_res.is_err(), "expected simulated panic");
        let path = leaked_path
            .into_inner()
            .unwrap()
            .expect("path captured before panic");
        assert!(
            !path.exists(),
            "temp file {} remained after panic unwind",
            path.display()
        );
        assert_eq!(
            count_tmp_files(&dir),
            0,
            "residual .tmp files found in {} after panic",
            dir.display()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
