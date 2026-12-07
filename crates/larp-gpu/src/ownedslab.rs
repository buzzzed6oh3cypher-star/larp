//! Host copies of memory the GPU owns outside the title's alias pool
//! (`crate::shadow`'s owned copies), placed in heaps shared by many.
//! The opt-in uploaded-object path also uses fresh, disjoint 64 KiB ranges
//! in these same heaps, preserving its legacy COMMON resource state.
//!
//! Each such copy was a committed buffer of its own. Making one is a call
//! into the kernel, 1 to 3 ms on an RTX 5060, on the title's render thread
//! that binds the view asking for it. A frame reset made about 210 of them
//! in one frame (190 to 370 ms of the reset's stall), and the world's entry
//! 2,320 (640 ms). Placing a buffer in a heap made already takes
//! microseconds.
//!
//! A copy is placed at the next free offset of the heap made last, and a
//! range is never placed twice: a heap is zeroed when it is made, so a copy
//! starts with zeroed bytes, as a committed buffer did. When a copy does not
//! fit, a new heap is made and the last one is let go here: each placed copy
//! holds its heap and accounting token in COM private data, so a heap goes with the last
//! copy in it, after the card is done with that copy. A copy larger than
//! [`LARGEST`] is committed as before, and so is one whose heap or placement
//! the host refuses.
//!
//! **What heaps keep.** A copy that lives on keeps its whole heap, with the
//! ranges of copies gone before it. So the bytes of the copies alive
//! (`Counts::live`) and of the heaps they keep (`Counts::kept`) are
//! counted through the resource's real COM lifetime (including clones that
//! outlive a Shadow), and a heap is made only while the heaps kept, with it, stay
//! within twice the copies alive and [`SLACK`] ([`may_grow`]). Past that a
//! copy is committed on its own until copies are let go. So the heaps
//! kept never pass twice the most bytes of copies alive at once, the slack
//! and the heap being filled; a committed buffer each kept the bytes alive.

use std::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{AcqRel, Relaxed},
};
use std::sync::{Arc, Mutex};

use std::ffi::c_void;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, ID3D12Heap, ID3D12Resource,
};
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// The bytes of a heap.
const HEAP: u64 = 16 << 20;
/// The largest copy placed: one heap holds 16 of them at least.
const LARGEST: u64 = 1 << 20;
/// A buffer's placement alignment.
const ALIGN: u64 = 1 << 16;
/// What the heaps kept may hold past twice the copies alive.
const SLACK: u64 = 64 << 20;

/// The bytes of copies placed and alive, and of the heaps that hold them
/// (with the one placed in now).
#[derive(Default)]
struct Counts {
    live: AtomicU64,
    kept: AtomicU64,
}

static COUNTS: Counts = Counts {
    live: AtomicU64::new(0),
    kept: AtomicU64::new(0),
};
static ATTACHED: AtomicU64 = AtomicU64::new(0);
static UPLOADED_ATTACHED: AtomicU64 = AtomicU64::new(0);
static UPLOADED_FALLBACK: AtomicU64 = AtomicU64::new(0);

pub(crate) fn uploaded_usage() -> (u64, u64) {
    (UPLOADED_ATTACHED.load(Relaxed), UPLOADED_FALLBACK.load(Relaxed))
}

/// Diagnostic snapshot; no locks or per-frame queries of the driver.
pub(crate) fn usage() -> (u64, u64, u64) {
    (
        COUNTS.live.load(Relaxed),
        COUNTS.kept.load(Relaxed),
        ATTACHED.load(Relaxed),
    )
}

/// A heap's share of `Counts::kept`, given back when the last copy in it
/// and the heap's turn as the one placed in are over.
struct Book {
    counts: &'static Counts,
}

impl Drop for Book {
    fn drop(&mut self) {
        self.counts.kept.fetch_sub(HEAP, Relaxed);
    }
}

/// A copy's place: attached to its resource, it counts the bytes as alive
/// until the resource's final COM reference is released.
pub(crate) struct Placed {
    book: Arc<Book>,
    bytes: u64,
}

impl Drop for Placed {
    fn drop(&mut self) {
        self.book.counts.live.fetch_sub(self.bytes, Relaxed);
    }
}

/// Where in a heap whose next free offset is `next` a buffer of `size`
/// bytes goes (the offset, and the next free one after it); `None` if it
/// does not fit.
fn fit(next: u64, size: u64) -> Option<(u64, u64)> {
    let at = next.checked_next_multiple_of(ALIGN)?;
    let end = at.checked_add(size.checked_next_multiple_of(ALIGN)?)?;
    (end <= HEAP).then_some((at, end))
}

/// Whether one more heap may be made for a copy of `size` bytes, with
/// `live` bytes of copies alive and `kept` bytes of heaps kept.
fn may_grow(live: u64, kept: u64, size: u64) -> bool {
    kept.saturating_add(HEAP)
        <= live
            .saturating_add(size)
            .saturating_mul(2)
            .saturating_add(SLACK)
}

/// The heap placed in now, and its next free offset.
struct Now<H> {
    heap: H,
    next: u64,
    book: Arc<Book>,
}

/// The heaps copies are placed in, of `H` (a host heap; a stand-in in the
/// tests).
struct Slabs<H> {
    counts: &'static Counts,
    now: Option<Now<H>>,
}

impl<H: Clone> Slabs<H> {
    /// A heap and an offset in it, never placed before, for a buffer of
    /// `size` bytes, made by `make` if the last does not hold it; `None`
    /// for a copy to commit on its own.
    fn place(&mut self, size: u64, make: impl FnOnce() -> Option<H>) -> Option<(H, u64, Placed)> {
        if size == 0 || size > LARGEST {
            return None;
        }
        let bytes = size.next_multiple_of(ALIGN);
        let counts = self.counts;
        if let Some(n) = self.now.as_mut()
            && let Some((at, end)) = fit(n.next, bytes)
        {
            n.next = end;
            counts.live.fetch_add(bytes, Relaxed);
            let placed = Placed {
                book: n.book.clone(),
                bytes,
            };
            return Some((n.heap.clone(), at, placed));
        }
        // The last heap is let go here: the copies in it hold it.
        self.now = None;
        if !may_grow(counts.live.load(Relaxed), counts.kept.load(Relaxed), bytes) {
            return None;
        }
        let heap = make()?;
        counts.kept.fetch_add(HEAP, Relaxed);
        let book = Arc::new(Book { counts });
        let (at, end) = fit(0, bytes)?;
        counts.live.fetch_add(bytes, Relaxed);
        let placed = Placed {
            book: book.clone(),
            bytes,
        };
        self.now = Some(Now {
            heap: heap.clone(),
            next: end,
            book,
        });
        Some((heap, at, placed))
    }
}

static SLABS: Mutex<Slabs<ID3D12Heap>> = Mutex::new(Slabs {
    counts: &COUNTS,
    now: None,
});

/// A heap and an offset in it, never placed before, for a buffer of
/// `size` bytes, and the place to keep with the copy; `None` for a copy to
/// commit on its own.
pub(crate) fn place(size: u64) -> Option<(ID3D12Heap, u64, Placed)> {
    if size == 0 || size > LARGEST || !crate::perf_flags::opt_owned_slab() {
        return None;
    }
    SLABS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .place(size, make)
}

/// Allocate the GPU copy of a buffer object in the upload class.
/// Only the 64 KiB size seen in the allocation-stall trace is eligible.
/// The original COMMON-state buffer, upload ordering and committed fallback
/// remain intact. Fresh disjoint offsets use the advanced non-aliasing model;
/// neither an existing resource nor a released range is overwritten.
/// Charge new physical heaps to the existing card-memory headroom policy.
#[track_caller]
pub(crate) fn uploaded_buffer(size: u64) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    if crate::perf_flags::opt_uploaded_slab() && size == ALIGN {
        let slot = SLABS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .place(size, || {
                if crate::cardmem::may_place(HEAP) {
                    make()
                } else {
                    None
                }
            });
        if let Some((heap, offset, placed)) = slot
            && let Some(buffer) = host.uav_buffer_from(&heap, offset, size)
        {
            // Keep a local heap reference until the buffer is dropped even
            // if SetPrivateDataInterface fails.
            if attach(&buffer, heap.clone(), placed) {
                UPLOADED_ATTACHED.fetch_add(1, Relaxed);
                return Some(buffer);
            }
        }
        UPLOADED_FALLBACK.fetch_add(1, Relaxed);
    }
    host.uav_buffer(crate::hostmem::Pool::Copies, size)
}

// One private-data tag replaces the separate heap reference and the Shadow
// token. A descriptor or list may retain a bare ID3D12Resource after its
// Shadow goes; accounting must follow that resource, not the wrapper.
#[repr(C)]
struct ResourceHold {
    methods: &'static HoldMethods,
    refs: AtomicU32,
    _heap: ID3D12Heap,
    _placed: Placed,
}
#[repr(C)]
struct HoldMethods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}
static HOLD_METHODS: HoldMethods = HoldMethods {
    query: ResourceHold::query,
    add_ref: ResourceHold::add_ref,
    release: ResourceHold::release,
};
const HOLD_KEY: GUID = GUID::from_u128(0x75bf132e_ba6d_4392_b268_58f971c2cce0);

impl ResourceHold {
    unsafe extern "system" fn query(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: caller supplies valid COM query pointers and live self.
        unsafe {
            *out = std::ptr::null_mut();
            if !iid.is_null() && *iid == IUnknown::IID {
                Self::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }
    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: live ResourceHold.
        unsafe { &*this.cast::<Self>() }.refs.fetch_add(1, Relaxed) + 1
    }
    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: live ResourceHold, last reference owns Box.
        let left = unsafe { &*this.cast::<Self>() }.refs.fetch_sub(1, AcqRel) - 1;
        if left == 0 {
            drop(unsafe { Box::from_raw(this.cast::<Self>()) });
        }
        left
    }
}

/// Keep both the heap and its accounting until the actual resource dies.
/// On refusal the tag is dropped, and the caller uses a committed buffer.
pub(crate) fn attach(resource: &ID3D12Resource, heap: ID3D12Heap, placed: Placed) -> bool {
    let hold = Box::into_raw(Box::new(ResourceHold {
        methods: &HOLD_METHODS,
        refs: AtomicU32::new(1),
        _heap: heap,
        _placed: placed,
    }));
    // SAFETY: the IUnknown above has the same layout and lifetime contract
    // as the existing hostmem tag.
    let unknown = unsafe { IUnknown::from_raw(hold.cast()) };
    match unsafe { resource.SetPrivateDataInterface(&HOLD_KEY, &unknown) } {
        Ok(()) => {
            ATTACHED.fetch_add(1, Relaxed);
            true
        }
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(error=%e, "owned slab: cannot attach lifetime tag; using committed buffers"));
            false
        }
    }
}

fn make() -> Option<ID3D12Heap> {
    let host = crate::host::host()?;
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: HEAP,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.as_ref().ok().and(heap) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(error = ?made.err(), "host copies: no heap to place them in: each is made on its own (said once)")
        });
        return None;
    };
    crate::hostmem::heap(crate::hostmem::Pool::Copies, &heap);
    // The committed GPU-owned buffers use Elevated; preserve that tier for
    // the physical allocation shared by placed buffers.
    crate::residency::set_heap(&host.device, &heap, crate::residency::Priority::Elevated);
    crate::host::name(&heap, || "shared GPU buffer copies".to_owned());
    tracing::debug!(
        live_mb = COUNTS.live.load(Relaxed) >> 20,
        kept_mb = (COUNTS.kept.load(Relaxed) + HEAP) >> 20,
        "host copies: a heap made for copies of memory the GPU owns"
    );
    Some(heap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts() -> &'static Counts {
        Box::leak(Box::default())
    }

    #[test]
    fn copies_are_placed_one_after_another_on_64_kib() {
        assert_eq!(fit(0, 1), Some((0, ALIGN)));
        assert_eq!(fit(ALIGN, 3 * ALIGN), Some((ALIGN, 4 * ALIGN)));
        assert_eq!(fit(ALIGN + 1, ALIGN), Some((2 * ALIGN, 3 * ALIGN)));
    }

    #[test]
    fn a_copy_that_does_not_fit_asks_for_a_new_heap() {
        assert_eq!(fit(HEAP - ALIGN, ALIGN), Some((HEAP - ALIGN, HEAP)));
        assert_eq!(fit(HEAP - ALIGN, ALIGN + 1), None);
        assert_eq!(fit(HEAP, 1), None);
        assert_eq!(fit(u64::MAX - 1, ALIGN), None);
    }

    #[test]
    fn the_largest_copy_fits_a_fresh_heap_many_times() {
        const { assert!(LARGEST <= HEAP / 16) };
        assert_eq!(fit(0, LARGEST), Some((0, LARGEST)));
    }

    #[test]
    fn copies_and_heaps_are_counted_until_let_go() {
        let c = counts();
        let mut slabs = Slabs::<u32> {
            counts: c,
            now: None,
        };
        let a = slabs.place(1, || Some(1)).unwrap();
        let b = slabs.place(ALIGN + 1, || unreachable!()).unwrap();
        assert_eq!((a.0, a.1, b.0, b.1), (1, 0, 1, ALIGN));
        assert_eq!(
            (c.live.load(Relaxed), c.kept.load(Relaxed)),
            (3 * ALIGN, HEAP)
        );
        assert!(slabs.place(LARGEST + 1, || unreachable!()).is_none());
        drop((a, b));
        assert_eq!(c.live.load(Relaxed), 0);
        // The heap placed in now is still kept.
        assert_eq!(c.kept.load(Relaxed), HEAP);
        slabs.now = None;
        assert_eq!(c.kept.load(Relaxed), 0);
    }

    /// Places 200,000 copies of 64 KiB, the `n`th let go `life(n)` copies
    /// later (never for `None`), and checks after each that the heaps kept
    /// stay within twice the most copies alive so far, the slack and the
    /// heap being filled. Returns the copies placed, those left to commit,
    /// and the bytes of copies alive and of heaps kept at the end.
    fn churn(life: impl Fn(u32) -> Option<u32>) -> (u32, u32, u64, u64) {
        let c = counts();
        let mut slabs = Slabs::<u32> {
            counts: c,
            now: None,
        };
        let mut alive: std::collections::BTreeMap<u32, Vec<Placed>> = Default::default();
        let mut forever = Vec::new();
        let (mut placed, mut committed, mut most) = (0, 0, 0);
        for n in 0..200_000u32 {
            alive.remove(&n);
            match slabs.place(ALIGN, || Some(n)) {
                Some((_, _, p)) => {
                    placed += 1;
                    match life(n) {
                        Some(l) => alive.entry(n + l.max(1)).or_default().push(p),
                        None => forever.push(p),
                    }
                }
                None => committed += 1,
            }
            let (live, kept) = (c.live.load(Relaxed), c.kept.load(Relaxed));
            most = most.max(live);
            assert!(
                kept <= 2 * most + SLACK + HEAP,
                "kept {kept} most alive {most} at {n}"
            );
        }
        (
            placed,
            committed,
            c.live.load(Relaxed),
            c.kept.load(Relaxed),
        )
    }

    /// Copies let go after a few hundred others, as a frame's are: all are
    /// placed.
    #[test]
    fn short_lived_copies_are_all_placed() {
        let (placed, committed, _, kept) = churn(|n| Some(200 + n % 300));
        assert_eq!((placed, committed), (200_000, 0));
        // The copies of about two heaps alive at the end.
        assert!(kept <= 3 * HEAP, "kept {kept}");
    }

    /// Lifetimes from one copy to about 100,000, spread: the heaps kept stay
    /// within the bound, and every copy is placed or committed.
    #[test]
    fn staggered_lifetimes_stay_within_the_bound() {
        let (placed, committed, _, _) = churn(|n| Some(n.wrapping_mul(2_654_435_761) % 100_000));
        assert_eq!(placed + committed, 200_000);
    }

    /// One copy in seven kept for good pins every heap: past the bound the
    /// rest are committed on their own, and the heaps kept stay within it.
    #[test]
    fn copies_kept_for_good_fall_back_to_their_own_buffers() {
        let (placed, committed, _, _) = churn(|n| (n % 7 != 0).then_some(300));
        assert!(
            placed > 0 && committed > 0,
            "placed {placed} committed {committed}"
        );
    }

    #[test]
    fn refused_heap_creation_leaves_accounting_balanced() {
        let c = counts();
        let mut slabs = Slabs::<u32> {
            counts: c,
            now: None,
        };
        assert!(slabs.place(ALIGN, || None).is_none());
        assert_eq!((c.live.load(Relaxed), c.kept.load(Relaxed)), (0, 0));
        assert!(slabs.place(0, || unreachable!()).is_none());
        assert!(slabs.place(LARGEST + 1, || unreachable!()).is_none());
        let (heap, at, placed) = slabs.place(ALIGN, || Some(7)).unwrap();
        assert_eq!((heap, at), (7, 0));
        drop(placed);
        slabs.now = None;
        assert_eq!((c.live.load(Relaxed), c.kept.load(Relaxed)), (0, 0));
    }

    mod hardware {
        use super::*;
        use crate::{
            host::{Host, host},
            hostmem::Pool,
            shadow::Shadow,
        };
        use std::time::Instant;
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS,
            IDXGIAdapter1, IDXGIFactory4,
        };
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

        fn adapter_queue(host: &Host) -> ID3D12CommandQueue {
            unsafe {
                let factory: IDXGIFactory4 =
                    CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
                let adapter: IDXGIAdapter1 = factory
                    .EnumAdapterByLuid(host.device.GetAdapterLuid())
                    .unwrap();
                let desc = adapter.GetDesc1().unwrap();
                assert_eq!(desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32, 0);
                eprintln!(
                    "D3D12 adapter: {}; shared slabs: {}",
                    String::from_utf16_lossy(&desc.Description).trim_end_matches('\0'),
                    crate::perf_flags::opt_owned_slab()
                );
                host.device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                        ..Default::default()
                    })
                    .unwrap()
            }
        }

        fn copy_to_or_from(
            host: &Host,
            queue: &ID3D12CommandQueue,
            buffers: &[ID3D12Resource],
            linear: &ID3D12Resource,
            write: bool,
        ) {
            let list = host.new_list().expect("graphics list");
            let mut at = 0;
            for buffer in buffers {
                unsafe {
                    let size = buffer.GetDesc().Width;
                    if write {
                        list.list.CopyBufferRegion(buffer, 0, linear, at, size);
                    } else {
                        list.list.CopyBufferRegion(linear, at, buffer, 0, size);
                    }
                    at += size;
                }
            }
            list.close();
            // SAFETY: every resource and the list stay alive through a
            // bounded fence wait, no concurrent accesses to these buffers.
            unsafe {
                let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
                let event = CreateEventW(None, false, false, None).unwrap();
                queue.ExecuteCommandLists(&[Some(list.list.cast().unwrap())]);
                queue.Signal(&fence, 1).unwrap();
                fence.SetEventOnCompletion(1, event).unwrap();
                let waited = WaitForSingleObject(event, 10_000);
                CloseHandle(event).unwrap();
                assert_eq!(waited, WAIT_OBJECT_0, "shared heap hardware fence");
                assert_eq!(fence.GetCompletedValue(), 1);
                host.device.GetDeviceRemovedReason().unwrap();
            }
        }

        fn readback(
            host: &Host,
            queue: &ID3D12CommandQueue,
            buffers: &[ID3D12Resource],
        ) -> Vec<u8> {
            let size: u64 = buffers.iter().map(|r| unsafe { r.GetDesc().Width }).sum();
            let readback = host
                .read_back_buffer(Pool::ReadBack, size)
                .expect("readback");
            copy_to_or_from(host, queue, buffers, &readback, false);
            unsafe {
                let mut ptr = std::ptr::null_mut();
                let range = D3D12_RANGE {
                    Begin: 0,
                    End: size as usize,
                };
                readback.Map(0, Some(&range), Some(&mut ptr)).unwrap();
                let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), size as usize).to_vec();
                readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
                bytes
            }
        }

        fn new_copy(index: usize, size: u64) -> Shadow {
            // Synthetic, non-registered guest addresses. owned_copy does
            // not read title memory; it creates its true GPU-only buffer.
            Shadow::owned_copy_for_test(0x7e00_6000_0000 + index as u64 * (4 << 20), size)
                .expect("production owned title copy")
        }

        #[test]
        #[ignore = "requires hardware D3D12 with enhanced barriers; isolated process"]
        fn production_owned_copies_zero_and_isolate_bytes_on_hardware() {
            let host = host().expect("Larp D3D12 device");
            let queue = adapter_queue(host);
            let enabled = crate::perf_flags::opt_owned_slab();
            let before = usage();
            assert_eq!(before, (0, 0, 0), "isolated process");
            // Cross the 16 MiB heap boundary; also force the large-buffer
            // committed path even when shared heaps are enabled.
            let mut sizes = vec![LARGEST; 20];
            sizes.extend([ALIGN, 2 * ALIGN, LARGEST + ALIGN]);
            let total: usize = sizes.iter().sum::<u64>() as usize;
            let copies: Vec<_> = sizes
                .iter()
                .enumerate()
                .map(|(i, &size)| new_copy(i, size))
                .collect();
            let buffers: Vec<_> = copies.iter().map(|s| s.buffer.clone()).collect();
            let after = usage();
            let eligible = sizes[..22].iter().sum::<u64>();
            if enabled {
                assert_eq!(after, (eligible, 2 * HEAP, 22));
            } else {
                assert_eq!(after, before);
            }
            assert_eq!(
                readback(host, &queue, &buffers),
                vec![0u8; total],
                "fresh buffers must be zero"
            );
            // Write distinctive full-buffer contents, spanning every byte
            // of every placement. Neighboring buffers may not alias.
            let mut expected = Vec::with_capacity(total);
            for (i, &size) in sizes.iter().enumerate() {
                expected
                    .extend((0..size).map(|j| ((i as u64 * 17 + j * 11 + (j >> 8)) % 251) as u8));
            }
            let (upload, ptr) = host
                .upload_buffer(Pool::Upload, total as u64)
                .expect("upload");
            unsafe {
                std::ptr::copy_nonoverlapping(expected.as_ptr(), ptr, total);
                upload.Unmap(0, None);
            }
            copy_to_or_from(host, &queue, &buffers, &upload, true);
            assert_eq!(
                readback(host, &queue, &buffers),
                expected,
                "distinct placement payloads"
            );
            // Bare COM references intentionally outlive their Shadow.
            // The heap-growth bound must still account for their bytes.
            drop(copies);
            assert_eq!(usage(), after, "COM references still hold every resource");
            let first = buffers[0].clone();
            drop(buffers);
            if enabled {
                assert_eq!(usage().0, LARGEST);
                assert_eq!(
                    usage().1,
                    2 * HEAP,
                    "old heap pinned by resource, current heap kept"
                );
            }
            // Fresh placements must not reuse an old range or overwrite
            // a buffer retained by a descriptor/list.
            let later: Vec<_> = (0..18).map(|i| new_copy(100 + i, LARGEST)).collect();
            let late_buffers: Vec<_> = later.iter().map(|s| s.buffer.clone()).collect();
            assert_eq!(
                readback(host, &queue, &late_buffers),
                vec![0u8; 18 * LARGEST as usize],
                "fresh bytes after churn"
            );
            assert_eq!(
                readback(host, &queue, std::slice::from_ref(&first)),
                expected[..LARGEST as usize],
                "old COM resource still valid"
            );
            drop((late_buffers, later, first));
            if enabled {
                assert_eq!(usage().0, 0, "all placed resource bytes released");
                assert_eq!(usage().1, HEAP, "only current slab retained");
                // Test process only: release the allocator's idle slab.
                SLABS.lock().unwrap().now = None;
                assert_eq!(usage().1, 0);
            } else {
                assert_eq!(usage(), before);
            }
            assert_eq!(host.log_messages(), None, "D3D12 validation error");
            eprintln!(
                "verified zero initialization, distinct writes, large fallback, COM lifetime and fresh placement after churn"
            );
        }

        fn new_uploaded_copy(index: usize, size: u64) -> Shadow {
            Shadow::uploaded_copy_for_test(0x7e00_8000_0000 + index as u64 * (4 << 20), size)
                .expect("production uploaded buffer object")
        }

        #[test]
        #[ignore = "requires hardware D3D12; isolated process"]
        fn production_uploaded_copies_zero_isolate_and_retain_on_hardware() {
            let host = host().expect("Larp D3D12 device");
            let queue = adapter_queue(host);
            let enabled = crate::perf_flags::opt_uploaded_slab();
            let owned = crate::perf_flags::opt_owned_slab();
            assert_eq!(usage(), (0, 0, 0));
            assert_eq!(uploaded_usage(), (0, 0));
            // Mix one enhanced-barrier copy with legacy COMMON buffers and
            // cross a physical heap boundary. A 128 KiB object stays committed.
            let mut copies = vec![new_copy(0, ALIGN)];
            copies.extend((0..260).map(|i| new_uploaded_copy(i, ALIGN)));
            copies.push(new_uploaded_copy(300, 2 * ALIGN));
            let buffers: Vec<_> = copies.iter().map(|s| s.buffer.clone()).collect();
            let eligible = (if enabled { 260 } else { 0 }) + u64::from(owned);
            let after = usage();
            assert_eq!(after.0, eligible * ALIGN);
            assert_eq!(after.2, eligible);
            assert_eq!(uploaded_usage(), (if enabled { 260 } else { 0 }, 0));
            let total = (263 * ALIGN) as usize;
            assert_eq!(readback(host, &queue, &buffers), vec![0u8; total]);
            let expected: Vec<u8> = (0..total)
                .map(|j| ((j / ALIGN as usize * 17 + j * 11 + (j >> 8)) % 251) as u8)
                .collect();
            let (upload, ptr) = host.upload_buffer(Pool::Upload, total as u64).unwrap();
            unsafe {
                std::ptr::copy_nonoverlapping(expected.as_ptr(), ptr, total);
                upload.Unmap(0, None);
            }
            copy_to_or_from(host, &queue, &buffers, &upload, true);
            assert_eq!(readback(host, &queue, &buffers), expected);
            drop(copies);
            assert_eq!(usage(), after, "COM references retain all placements");
            let first = buffers[1].clone();
            drop(buffers);
            assert_eq!(usage().0, if enabled { ALIGN } else { 0 });
            let later: Vec<_> = (0..260).map(|i| new_uploaded_copy(400 + i, ALIGN)).collect();
            let late_buffers: Vec<_> = later.iter().map(|s| s.buffer.clone()).collect();
            assert_eq!(
                readback(host, &queue, &late_buffers),
                vec![0u8; 260 * ALIGN as usize]
            );
            assert_eq!(
                readback(host, &queue, std::slice::from_ref(&first)),
                expected[ALIGN as usize..2 * ALIGN as usize],
                "a retained uploaded resource is not overwritten"
            );
            drop((late_buffers, later, first));
            assert_eq!(usage().0, 0);
            SLABS.lock().unwrap().now = None;
            assert_eq!(usage().1, 0);
            assert_eq!(host.log_messages(), None, "D3D12 validation error");
            eprintln!("uploaded slab correctness: enabled={enabled} owned={owned}, zero initialization, full-buffer writes, mixed states, fallback, COM retention and churn passed");
        }

        #[test]
        #[ignore = "isolated hardware allocation microbenchmark; run on and off in separate processes"]
        fn uploaded_copy_burst_benchmark_on_hardware() {
            let host = host().expect("Larp D3D12 device");
            let _queue = adapter_queue(host);
            let enabled = crate::perf_flags::opt_uploaded_slab();
            for round in 0..8 {
                let before = uploaded_usage();
                let mut held = Vec::with_capacity(59);
                for n in [33, 26] {
                    let mut times = Vec::with_capacity(n);
                    let start = Instant::now();
                    for i in 0..n {
                        let t = Instant::now();
                        held.push(new_uploaded_copy(held.len() + i, ALIGN));
                        times.push(t.elapsed().as_nanos());
                    }
                    let total = start.elapsed().as_nanos();
                    times.sort_unstable();
                    eprintln!(
                        "uploaded_burst,enabled={},round={},n={},total_ns={},p50_ns={},p95_ns={},max_ns={}",
                        enabled, round, n, total, times[n / 2],
                        times[(n * 95).div_ceil(100) - 1], times[n - 1]
                    );
                }
                let after = uploaded_usage();
                assert_eq!(after.0 - before.0, if enabled { 59 } else { 0 });
                assert_eq!(after.1 - before.1, 0);
                drop(held);
                assert_eq!(usage().0, 0);
            }
        }

        #[test]
        #[ignore = "isolated hardware allocation microbenchmark; run on and off in separate processes"]
        fn owned_copy_allocation_benchmark_on_hardware() {
            let host = host().expect("Larp D3D12 device");
            let _queue = adapter_queue(host);
            let enabled = crate::perf_flags::opt_owned_slab();
            const N: usize = 256;
            for round in 0..6 {
                let before = usage();
                let mut held = Vec::with_capacity(N);
                let mut times = Vec::with_capacity(N);
                let start = Instant::now();
                for i in 0..N {
                    let size = [ALIGN, 2 * ALIGN, 4 * ALIGN, 8 * ALIGN][i % 4];
                    let t = Instant::now();
                    held.push(new_copy(i, size));
                    times.push(t.elapsed().as_nanos());
                }
                let total = start.elapsed().as_nanos();
                let after = usage();
                assert_eq!(after.2 - before.2, if enabled { N as u64 } else { 0 });
                times.sort_unstable();
                eprintln!(
                    "alloc_trial,enabled={},round={},n={},total_ns={},p50_ns={},p95_ns={},max_ns={},live_bytes={},kept_bytes={}",
                    enabled,
                    round,
                    N,
                    total,
                    times[N / 2],
                    times[(N * 95).div_ceil(100) - 1],
                    times[N - 1],
                    after.0,
                    after.1
                );
                drop(held);
                assert_eq!(usage().0, 0);
            }
        }
    }
}
