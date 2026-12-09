//! Where the layer's own device memory goes: by pool (what it is for) and
//! by place (the card's memory or the PC's), with the process's commit
//! beside it, in a log line every five seconds (`MIRANDA_MEMORY_POOLS=1`;
//! off by default).
//!
//! Why: private bytes reached 36 to 41 GB while the world loaded on a 32 GB
//! PC, and the commit left fell to 5 MB once. The memory map names the big
//! allocations by size and says nothing of whose they are; "other code's
//! memory in the default heap" (about 2.2 GB) and "our blocks of 1 to 32
//! MB" (about 460 MB) stayed unexplained. Card memory counts as the
//! process's commit too. A line that says, second by second, how much each
//! pool holds and what the process's commit is shows what grows at the
//! load's peak, and what is in no pool.
//!
//! What is counted, and its bytes:
//! - A committed resource ([`committed`]): a buffer's width on 64 KiB, a
//!   texture's `GetResourceAllocationInfo` size.
//! - A heap ([`heap`]): its size. Resources placed in it take nothing more
//!   (the pieces of `crate::pool`'s blocks, of `crate::tiles`' heaps), so
//!   what a block holds beyond its pieces shows as the pool's size.
//! - Command allocators and lists ([`allocator`], [`list`]): counted alive
//!   and made. The host tells no allocator's size; [`measured`] sums how
//!   much the process's commit grew while some were made (at creation only:
//!   what recording grows them by is not seen).
//! - A descriptor heap ([`descriptors`]): its descriptors times the
//!   increment size of its kind. Shader-visible heaps are counted as the
//!   card's, the others as the PC's (a guess: the host places them).
//!
//! Not counted: resources over title memory (`crate::inplace`), reserved
//! resources (their memory is a heap's, counted there), swap chain, queues,
//! fences, query heaps, pipelines (the pipeline library's file is told
//! from `crate::pipeline::kept`), and what the driver takes for itself. The
//! card's use as the system counts it, less what is named here, is the
//! card memory no pool names.
//!
//! The pool of a committed buffer comes from what it is (a read-back heap,
//! an upload heap) and from the file of the code that asked for it (the
//! functions that make buffers are `#[track_caller]`: [`pool_for_file`]).
//! Textures are told from render targets by their flags. Whatever else is
//! `Other`, and the log line lists the places (file and line) holding most,
//! so "other" can be broken down without a change of code.
//!
//! A count ends when the host destroys the object: a private-data object of
//! the resource's or heap's ([`Tag`]), which the host releases then, so no
//! release path of ours has to know of the account. Each tag costs one
//! `SetPrivateDataInterface` and two atomic additions; with the switch off
//! each call site costs one load of a flag. Not measured in a run.

use std::ffi::c_void;
use std::panic::Location;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// Whether memory is counted by pool and the line is logged
/// (`MIRANDA_MEMORY_POOLS=1`; off by default).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MIRANDA_MEMORY_POOLS").is_some_and(|v| v == "1"))
}

/// What memory is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Pool {
    /// Host copies of title memory (`crate::shadow`, `crate::ahead`):
    /// the card's side and the PC's side of its windows and buffers.
    TitleCopies,
    /// Texture objects and the memory the texture code stages through
    /// (`crate::resource`, `crate::texture`, `crate::tiles`), and the
    /// blocks textures are cut from (`crate::pool`).
    Textures,
    /// Render targets and depth textures (told by their flags), and the
    /// heaps the title's aliased targets share (`crate::alias_rt`).
    RenderTargets,
    /// Upload memory the CPU fills for the card to read.
    Upload,
    /// The memory a submission's changed title memory is sent in
    /// (`crate::host::send`).
    Send,
    /// Blocks of 64 MB that small upload, shared and staging buffers are
    /// cut from (`crate::pool`): the block's whole size, not the buffers'.
    Blocks,
    /// Memory the card writes for the CPU to read.
    ReadBack,
    /// Descriptor heaps.
    Descriptors,
    /// Whatever no other pool names.
    Other,
}

/// Every pool, in [`Pool`]'s order.
pub(crate) const POOLS: [Pool; 9] = [
    Pool::TitleCopies,
    Pool::Textures,
    Pool::RenderTargets,
    Pool::Upload,
    Pool::Send,
    Pool::Blocks,
    Pool::ReadBack,
    Pool::Descriptors,
    Pool::Other,
];
const N: usize = POOLS.len();

impl Pool {
    /// Its name in the log line.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Pool::TitleCopies => "title memory copies",
            Pool::Textures => "textures",
            Pool::RenderTargets => "render targets",
            Pool::Upload => "upload",
            Pool::Send => "send",
            Pool::Blocks => "buffer blocks",
            Pool::ReadBack => "read-back",
            Pool::Descriptors => "descriptor heaps",
            Pool::Other => "other",
        }
    }
}

/// Where memory lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Place {
    /// The card's own memory (heap types DEFAULT and GPU_UPLOAD, a custom
    /// heap in pool L1).
    Card,
    /// The PC's memory (UPLOAD, READBACK, a custom heap in pool L0).
    Pc,
}

/// The place of memory made with `heap`'s properties.
pub(crate) fn place_of(heap: &D3D12_HEAP_PROPERTIES) -> Place {
    match heap.Type {
        D3D12_HEAP_TYPE_DEFAULT | D3D12_HEAP_TYPE_GPU_UPLOAD => Place::Card,
        D3D12_HEAP_TYPE_CUSTOM if heap.MemoryPoolPreference == D3D12_MEMORY_POOL_L1 => Place::Card,
        _ => Place::Pc,
    }
}

/// The bytes a committed buffer of `width` takes: D3D12 places a buffer on
/// 64 KiB.
pub(crate) fn buffer_bytes(width: u64) -> u64 {
    width
        .max(1)
        .next_multiple_of(u64::from(D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT))
}

/// The pool a buffer made by code in `file` belongs to, if the file says
/// ([`Pool::Other`] if not): the files are those of this crate whose
/// buffers are one kind of memory. `file` is a `Location::file()`, with
/// either kind of slash.
pub(crate) fn pool_for_file(file: &str) -> Pool {
    const FILES: [(&str, Pool); 10] = [
        ("/src/host/send.rs", Pool::Send),
        ("/src/texture/ahead.rs", Pool::Textures),
        ("/src/shadow.rs", Pool::TitleCopies),
        ("/src/ahead.rs", Pool::TitleCopies),
        ("/src/pool.rs", Pool::Blocks),
        ("/src/texture.rs", Pool::Textures),
        ("/src/tiles.rs", Pool::Textures),
        ("/src/gpudetile.rs", Pool::Textures),
        ("/src/texback.rs", Pool::Textures),
        ("/src/resource.rs", Pool::Textures),
    ];
    let file = file.replace('\\', "/");
    FILES
        .iter()
        .find(|(suffix, _)| file.ends_with(suffix))
        .map_or(Pool::Other, |&(_, pool)| pool)
}

/// The pool of a committed resource: textures by their flags, buffers by
/// their heap and the file that asked for them.
pub(crate) fn pool_of(
    heap: &D3D12_HEAP_PROPERTIES,
    desc: &D3D12_RESOURCE_DESC,
    file: &str,
) -> Pool {
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER {
        let target =
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0;
        return if desc.Flags.0 & target != 0 {
            Pool::RenderTargets
        } else {
            Pool::Textures
        };
    }
    if heap.Type == D3D12_HEAP_TYPE_READBACK {
        return Pool::ReadBack;
    }
    match pool_for_file(file) {
        Pool::Other if heap.Type == D3D12_HEAP_TYPE_UPLOAD => Pool::Upload,
        pool => pool,
    }
}

/// The places (file and line of a call) that asked for memory, by number;
/// 0 is none, and the last number ([`SITES`] - 1) is all those past the
/// room for them.
static SITE_NAMES: Mutex<Vec<(&'static str, u32)>> = Mutex::new(Vec::new());
const SITES: usize = 512;

/// The number of the place a call was made from.
fn site(at: &'static Location<'static>) -> u16 {
    let mut names = SITE_NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = names
        .iter()
        .position(|&(file, line)| line == at.line() && file == at.file())
    {
        return (i + 1) as u16;
    }
    // Numbers 1 to SITES - 2 are places; the last number is the rest.
    if names.len() >= SITES - 2 {
        return (SITES - 1) as u16;
    }
    names.push((at.file(), at.line()));
    names.len() as u16
}

/// What the account says of one pool and place.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Cell {
    /// Bytes alive now, and the most there were at once.
    pub(crate) live: u64,
    pub(crate) peak: u64,
    /// Objects alive now.
    pub(crate) objects: u64,
    /// Objects and bytes made since the start.
    pub(crate) made: u64,
    pub(crate) made_bytes: u64,
}

/// A copy of the account, taken without a lock.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) cells: [[Cell; 2]; N],
    /// Allocators and lists: alive, made.
    pub(crate) allocators: [u64; 2],
    pub(crate) lists: [u64; 2],
}

impl Snapshot {
    /// Bytes alive in a place, over all pools.
    pub(crate) fn place_live(&self, place: Place) -> u64 {
        self.cells.iter().map(|c| c[place as usize].live).sum()
    }
}

/// The counts. A static for the layer's memory ([`ACCOUNT`]); a value of
/// its own in the tests.
pub(crate) struct Account {
    live: [[AtomicU64; 2]; N],
    peak: [[AtomicU64; 2]; N],
    objects: [[AtomicU64; 2]; N],
    made: [[AtomicU64; 2]; N],
    made_bytes: [[AtomicU64; 2]; N],
    /// Bytes alive by the place that asked ([`site`]).
    sites: [AtomicU64; SITES],
    /// Allocators, lists: alive, made.
    allocators: [AtomicU64; 2],
    lists: [AtomicU64; 2],
}

impl Account {
    pub(crate) const fn new() -> Account {
        Account {
            live: [const { [const { AtomicU64::new(0) }; 2] }; N],
            peak: [const { [const { AtomicU64::new(0) }; 2] }; N],
            objects: [const { [const { AtomicU64::new(0) }; 2] }; N],
            made: [const { [const { AtomicU64::new(0) }; 2] }; N],
            made_bytes: [const { [const { AtomicU64::new(0) }; 2] }; N],
            sites: [const { AtomicU64::new(0) }; SITES],
            allocators: [const { AtomicU64::new(0) }; 2],
            lists: [const { AtomicU64::new(0) }; 2],
        }
    }

    /// `bytes` of memory made in `pool` and `place` by `site`.
    pub(crate) fn made(&self, pool: Pool, place: Place, bytes: u64, site: u16) {
        let (p, q) = (pool as usize, place as usize);
        let live = self.live[p][q].fetch_add(bytes, Relaxed) + bytes;
        self.peak[p][q].fetch_max(live, Relaxed);
        self.objects[p][q].fetch_add(1, Relaxed);
        self.made[p][q].fetch_add(1, Relaxed);
        self.made_bytes[p][q].fetch_add(bytes, Relaxed);
        if let Some(s) = self.sites.get(usize::from(site)) {
            s.fetch_add(bytes, Relaxed);
        }
    }

    /// The memory [`Account::made`] counted is gone.
    pub(crate) fn gone(&self, pool: Pool, place: Place, bytes: u64, site: u16) {
        let (p, q) = (pool as usize, place as usize);
        self.live[p][q].fetch_sub(bytes, Relaxed);
        self.objects[p][q].fetch_sub(1, Relaxed);
        if let Some(s) = self.sites.get(usize::from(site)) {
            s.fetch_sub(bytes, Relaxed);
        }
    }

    /// A command allocator (`list` false) or list was made, or is gone.
    pub(crate) fn command(&self, list: bool, made: bool) {
        let counts = if list { &self.lists } else { &self.allocators };
        if made {
            counts[0].fetch_add(1, Relaxed);
            counts[1].fetch_add(1, Relaxed);
        } else {
            counts[0].fetch_sub(1, Relaxed);
        }
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        let mut s = Snapshot::default();
        for p in 0..N {
            for q in 0..2 {
                s.cells[p][q] = Cell {
                    live: self.live[p][q].load(Relaxed),
                    peak: self.peak[p][q].load(Relaxed),
                    objects: self.objects[p][q].load(Relaxed),
                    made: self.made[p][q].load(Relaxed),
                    made_bytes: self.made_bytes[p][q].load(Relaxed),
                };
            }
        }
        s.allocators = [
            self.allocators[0].load(Relaxed),
            self.allocators[1].load(Relaxed),
        ];
        s.lists = [self.lists[0].load(Relaxed), self.lists[1].load(Relaxed)];
        s
    }

    /// The `most` places holding the most bytes now, as (number, bytes).
    pub(crate) fn top_sites(&self, most: usize) -> Vec<(u16, u64)> {
        let mut all: Vec<(u16, u64)> = self
            .sites
            .iter()
            .enumerate()
            .map(|(i, b)| (i as u16, b.load(Relaxed)))
            .filter(|&(i, bytes)| i != 0 && bytes != 0 && bytes < u64::MAX / 2)
            .collect();
        all.sort_by_key(|&(_, bytes)| std::cmp::Reverse(bytes));
        all.truncate(most);
        all
    }
}

/// The layer's memory.
static ACCOUNT: Account = Account::new();

/// What the layer's memory account says now (counted only with [`on`]).
pub(crate) fn snapshot() -> Snapshot {
    ACCOUNT.snapshot()
}

/// What a tag counts.
#[derive(Clone, Copy)]
enum What {
    Memory {
        pool: Pool,
        place: Place,
        bytes: u64,
        site: u16,
    },
    Allocator,
    List,
}

/// The private-data object of a resource, heap or allocator: when the host
/// destroys that, it releases this, and what it counted is taken off.
#[repr(C)]
struct Tag {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    account: &'static Account,
    what: What,
}

struct Methods([*const (); 3]);
// SAFETY: function addresses only.
unsafe impl Sync for Methods {}
static TAG_METHODS: Methods = Methods([
    query as *const (),
    add_ref as *const (),
    release as *const (),
]);

unsafe extern "system" fn query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: COM's arguments.
    unsafe {
        if out.is_null() {
            return HRESULT(0x8000_4003_u32 as i32);
        }
        if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
            add_ref(this);
            *out = this;
            return HRESULT(0);
        }
        *out = std::ptr::null_mut();
    }
    HRESULT(0x8000_4002_u32 as i32)
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: one of ours, alive while a reference to it is.
    unsafe { (*this.cast::<Tag>()).references.fetch_add(1, Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: as above; the last reference frees the box it was made as.
    unsafe {
        let left = (*this.cast::<Tag>())
            .references
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel)
            - 1;
        if left == 0 {
            let gone = Box::from_raw(this.cast::<Tag>());
            match gone.what {
                What::Memory {
                    pool,
                    place,
                    bytes,
                    site,
                } => gone.account.gone(pool, place, bytes, site),
                What::Allocator => gone.account.command(false, false),
                What::List => gone.account.command(true, false),
            }
        }
        left
    }
}

/// Makes `object` take what `what` counted off `account` when the host
/// destroys it. What is counted is added first: if the host refuses the
/// private data, the tag is released at once and takes it off again.
fn attach(object: &ID3D12Object, account: &'static Account, what: What) {
    const KEY: GUID = GUID::from_u128(0x3b1d_84e6_72a9_4c05_a1f8_5d0e_96b3_c274);
    match what {
        What::Memory {
            pool,
            place,
            bytes,
            site,
        } => account.made(pool, place, bytes, site),
        What::Allocator => account.command(false, true),
        What::List => account.command(true, true),
    }
    let made = Box::into_raw(Box::new(Tag {
        methods: &TAG_METHODS.0,
        references: AtomicU32::new(1),
        account,
        what,
    }));
    // SAFETY: a COM object of ours with one reference, which this drops at
    // the end; the object takes its own.
    unsafe {
        let tag = IUnknown::from_raw(made.cast());
        let _ = object.SetPrivateDataInterface(&KEY, &tag);
    }
}

/// A committed resource was made with `heap` and `desc`: counts it by the
/// pool [`pool_of`] says, for as long as it lives. With the switch off:
/// nothing.
#[track_caller]
pub(crate) fn committed(
    resource: &ID3D12Resource,
    heap: &D3D12_HEAP_PROPERTIES,
    desc: &D3D12_RESOURCE_DESC,
) {
    if !on() {
        return;
    }
    let at = Location::caller();
    let pool = pool_of(heap, desc, at.file());
    committed_in(&ACCOUNT, resource, heap, desc, pool, at);
}

/// The device of `object`.
fn device_of(object: &ID3D12DeviceChild) -> Option<ID3D12Device> {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a plain query of a live object; the out pointer is ours.
    unsafe { object.GetDevice(&mut device) }.ok()?;
    device
}

fn committed_in(
    account: &'static Account,
    resource: &ID3D12Resource,
    heap: &D3D12_HEAP_PROPERTIES,
    desc: &D3D12_RESOURCE_DESC,
    pool: Pool,
    at: &'static Location<'static>,
) {
    let bytes = if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        buffer_bytes(desc.Width)
    } else {
        // SAFETY: plain queries of a live resource and its device.
        unsafe {
            device_of(resource)
                .map(|device| device.GetResourceAllocationInfo(0, &[*desc]).SizeInBytes)
                .filter(|&size| size != u64::MAX)
                .unwrap_or(0)
        }
    };
    let what = What::Memory {
        pool,
        place: place_of(heap),
        bytes,
        site: site(at),
    };
    attach(resource, account, what);
}

/// A heap was made: counted whole, in `pool`, for as long as it lives.
#[track_caller]
pub(crate) fn heap(heap: &ID3D12Heap, pool: Pool) {
    if !on() {
        return;
    }
    // SAFETY: a plain query of a live heap.
    let desc = unsafe { heap.GetDesc() };
    let what = What::Memory {
        pool,
        place: place_of(&desc.Properties),
        bytes: desc.SizeInBytes,
        site: site(Location::caller()),
    };
    attach(heap, &ACCOUNT, what);
}

/// A descriptor heap was made: counted in [`Pool::Descriptors`], for as
/// long as it lives.
#[track_caller]
pub(crate) fn descriptors(heap: &ID3D12DescriptorHeap) {
    if !on() {
        return;
    }
    // SAFETY: plain queries of a live heap and its device.
    let (desc, step) = unsafe {
        let desc = heap.GetDesc();
        (
            desc,
            device_of(heap).map_or(0, |d| d.GetDescriptorHandleIncrementSize(desc.Type)),
        )
    };
    let what = What::Memory {
        pool: Pool::Descriptors,
        place: descriptors_place(desc.Flags),
        bytes: u64::from(desc.NumDescriptors) * u64::from(step),
        site: site(Location::caller()),
    };
    attach(heap, &ACCOUNT, what);
}

/// Where a descriptor heap lies: shader-visible ones are counted as the
/// card's, the others as the PC's (a guess: the host places them).
pub(crate) fn descriptors_place(flags: D3D12_DESCRIPTOR_HEAP_FLAGS) -> Place {
    if flags.0 & D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE.0 != 0 {
        Place::Card
    } else {
        Place::Pc
    }
}

/// A command allocator was made: counted alive and made.
pub(crate) fn allocator(allocator: &ID3D12CommandAllocator) {
    if on() {
        attach(allocator, &ACCOUNT, What::Allocator);
    }
}

/// A command list was made: counted alive and made.
pub(crate) fn list(list: &ID3D12GraphicsCommandList) {
    if on() {
        attach(list, &ACCOUNT, What::List);
    }
}

/// How much the process's commit grew while allocators and lists were made
/// (summed, signed), and how many times that was measured: the host tells
/// no allocator's size. Another thread's allocation in between counts too,
/// so it is an estimate.
static MEASURED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Runs `make`, which makes command allocators and lists, and with the
/// switch on adds the growth of the process's commit across it to
/// [`MEASURED`] (a system call each side).
pub(crate) fn measured<R>(make: impl FnOnce() -> R) -> R {
    if !on() {
        return make();
    }
    let before = process_private();
    let made = make();
    let after = process_private();
    MEASURED[0].fetch_add(after.wrapping_sub(before), Relaxed);
    MEASURED[1].fetch_add(1, Relaxed);
    made
}

/// The process's commit (private bytes), in bytes.
pub(crate) fn process_private() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.PagefileUsage as u64
}

/// The system's commit in bytes: the total, the limit and the most it has
/// been (Windows' own), from `GetPerformanceInfo`. All processes, and the
/// commit of mapped sections (the title's physical pages) is in it, which
/// [`process_private`] does not have.
pub(crate) fn system_commit() -> Option<[u64; 3]> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetPerformanceInfo, PERFORMANCE_INFORMATION};
    let mut p = PERFORMANCE_INFORMATION {
        cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    // SAFETY: a sized structure the call fills in.
    if unsafe { K32GetPerformanceInfo(&mut p, p.cb) } == 0 {
        return None;
    }
    let page = p.PageSize as u64;
    Some([p.CommitTotal as u64 * page, p.CommitLimit as u64 * page, p.CommitPeak as u64 * page])
}

/// The line about the commit as the system counts it, beside the process's
/// own figure and what that figure leaves out.
pub(crate) fn commit_text(system: Option<[u64; 3]>, private: u64) -> String {
    let theirs = match system {
        Some([total, limit, peak]) => format!(
            "the system has {} MB committed of a limit of {} MB, {} MB left, and the most it has had since it started is {} MB (all processes, and the commit of mapped sections, the title's physical pages among them, is in it)",
            mb(total),
            mb(limit),
            mb(limit.saturating_sub(total)),
            mb(peak)
        ),
        None => "the system's commit is not known".to_owned(),
    };
    format!(
        "memory pools, commit: {theirs}; the process's own figure is {} MB (PagefileUsage, as in the line above): it does not count the commit of mapped sections, so a pool's commit shows in the system's figures and not in it",
        mb(private)
    )
}

/// What the PC has left to commit, in bytes (the system's, all processes).
pub(crate) fn commit_left() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    unsafe { GlobalMemoryStatusEx(&mut m) };
    m.ullAvailPageFile
}

/// The most the process's commit has been, and the least the PC has had
/// left, as seen once a second, with the account at the process's highest.
#[derive(Default)]
pub(crate) struct Watch {
    /// Seconds since the start, bytes of commit, commit left, the account.
    pub(crate) peak: Option<(u64, u64, u64, Snapshot)>,
    pub(crate) least_left: Option<(u64, u64)>,
    /// The commit of the peak the last line told.
    told: u64,
}

impl Watch {
    /// One look at second `secs`: the process's commit and the commit left.
    /// `account` is asked for only at a new peak.
    pub(crate) fn look(
        &mut self,
        secs: u64,
        private: u64,
        left: u64,
        account: impl FnOnce() -> Snapshot,
    ) {
        if self.peak.as_ref().is_none_or(|p| private > p.1) {
            self.peak = Some((secs, private, left, account()));
        }
        if self.least_left.is_none_or(|l| left < l.1) {
            self.least_left = Some((secs, left));
        }
    }

    /// The peak, if it is higher than when this last returned one.
    pub(crate) fn news(&mut self) -> Option<&(u64, u64, u64, Snapshot)> {
        let peak = self.peak.as_ref()?;
        if peak.1 <= self.told {
            return None;
        }
        self.told = peak.1;
        Some(peak)
    }
}

fn mb(bytes: u64) -> u64 {
    bytes >> 20
}

/// The pools as text: for each pool with something in it, its bytes alive
/// (and the most), and objects, by place.
pub(crate) fn pools_text(s: &Snapshot) -> String {
    let mut parts = Vec::new();
    for pool in POOLS {
        let c = s.cells[pool as usize];
        if c.iter().all(|c| c.made == 0) {
            continue;
        }
        let place = |name: &str, c: Cell| {
            (c.made != 0).then(|| {
                format!(
                    "{name} {} MB (most {}, {} alive, {} made)",
                    mb(c.live),
                    mb(c.peak),
                    c.objects,
                    c.made
                )
            })
        };
        let both: Vec<String> = [
            place("card", c[Place::Card as usize]),
            place("PC", c[Place::Pc as usize]),
        ]
        .into_iter()
        .flatten()
        .collect();
        parts.push(format!("{}: {}", pool.name(), both.join(", ")));
    }
    if parts.is_empty() {
        "nothing made yet".into()
    } else {
        parts.join("; ")
    }
}

/// The places holding most, as text.
pub(crate) fn sites_text(top: &[(String, u64)]) -> String {
    if top.is_empty() {
        return "none".into();
    }
    top.iter()
        .map(|(at, bytes)| format!("{at} {} MB", mb(*bytes)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The figures of a line about the process, in bytes.
pub(crate) struct Process {
    pub(crate) private: u64,
    pub(crate) left: u64,
    /// The card's use and budget as the system counts them, and the PC's
    /// memory the card holds in use; `None` before the device is there.
    pub(crate) card: Option<[u64; 3]>,
    /// The bytes alive in the Rust heap, if it is counted
    /// (`MIRANDA_HEAP_COUNT=1`, `crate::heapcount`).
    pub(crate) heap: Option<u64>,
}

/// The line about the process and what the pools hold of it.
pub(crate) fn totals_text(p: &Process, s: &Snapshot, watch: &Watch) -> String {
    let (card, pc) = (s.place_live(Place::Card), s.place_live(Place::Pc));
    let named = match p.card {
        Some([used, budget, shared]) => format!(
            "the card has {} MB in use of a budget of {} MB (the PC's memory in use by it: {} MB), of which the pools below name {} MB, so {} MB are in no pool",
            mb(used),
            mb(budget),
            mb(shared),
            mb(card),
            mb(used.saturating_sub(card))
        ),
        None => format!("the pools below name {} MB on the card", mb(card)),
    };
    let peak = watch.peak.as_ref().map_or(String::new(), |p| {
        format!(" (most so far {} MB at {} s)", mb(p.1), p.0)
    });
    let least = watch.least_left.map_or(String::new(), |l| {
        format!(" (least so far {} MB at {} s)", mb(l.1), l.0)
    });
    let unnamed = p.private.saturating_sub(pc);
    let rest = match p.heap {
        Some(heap) => format!(
            "{} MB of the Rust heap, and {} MB more: the title's own memory, the driver's and the runtime's",
            mb(heap),
            mb(unnamed.saturating_sub(heap))
        ),
        None => "the Rust heap, the title's own memory, the driver's and the runtime's".to_owned(),
    };
    format!(
        "memory pools (MIRANDA_MEMORY_POOLS=1): the process has {} MB committed{peak} (PagefileUsage: the commit of mapped sections is not in it) and the PC {} MB left to commit{least}; the pools name {} MB of the PC's memory, so {} MB of the process's commit are in no pool ({rest}); {named}",
        mb(p.private),
        mb(p.left),
        mb(pc),
        mb(unnamed),
    )
}

/// The line about command allocators and lists.
pub(crate) fn commands_text(s: &Snapshot, grew: i64, measured: u64) -> String {
    let per = if measured == 0 {
        0.0
    } else {
        grew as f64 / measured as f64 / f64::from(1 << 20)
    };
    format!(
        "memory pools, command allocators: {} alive of {} made, {} lists alive of {} made; the process's commit grew {:.0} MB over {measured} makings of an allocator with its list ({per:.2} MB each, an estimate: it counts other threads' allocations in between, and not what recording adds later)",
        s.allocators[0],
        s.allocators[1],
        s.lists[0],
        s.lists[1],
        grew as f64 / f64::from(1 << 20),
    )
}

/// What other code adds to the lines, each called as the lines are made:
/// the title's page pool (`miranda-hle`), the Rust heap.
static EXTRA: Mutex<Vec<fn() -> Option<String>>> = Mutex::new(Vec::new());

/// Adds a source of one more line to the lines of [`start`].
pub(crate) fn add_lines(source: fn() -> Option<String>) {
    EXTRA.lock().unwrap_or_else(|e| e.into_inner()).push(source);
}

/// Starts the thread that logs the lines every five seconds, if the switch
/// is on: it looks at the process's commit each second.
pub(crate) fn start() {
    if !on() && !crate::heapcount::on() {
        return;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let began = std::time::Instant::now();
        let thread = std::thread::Builder::new().name("miranda-memory-pools".into()).spawn(move || {
            let mut watch = Watch::default();
            let mut tick = 0u64;
            loop {
                tick += 1;
                std::thread::sleep(std::time::Duration::from_secs(1));
                let secs = began.elapsed().as_secs();
                let (private, left) = (process_private(), commit_left());
                if on() {
                    watch.look(secs, private, left, || ACCOUNT.snapshot());
                }
                crate::heapcount::sample();
                if tick.is_multiple_of(5) {
                    log(private, left, &mut watch);
                }
            }
        });
        tracing::info!(
            line = thread.is_ok(),
            "the memory by pool is logged every 5 s (MIRANDA_MEMORY_POOLS=1): what the layer's resources, heaps, descriptor heaps and command allocators hold, by pool and place, beside the process's commit"
        );
    });
}

/// The lines of this moment.
fn log(private: u64, left: u64, watch: &mut Watch) {
    if let Some(line) = crate::heapcount::line() {
        tracing::info!("{line}");
    }
    if !on() {
        return;
    }
    let snapshot = ACCOUNT.snapshot();
    let card = crate::host::host()
        .and_then(|h| h.video_memory_groups())
        .map(|[own, shared]| [own[1], own[0], shared[1]]);
    tracing::info!(
        "{}",
        totals_text(
            &Process {
                private,
                left,
                card,
                heap: crate::heapcount::live().map(|h| h.max(0) as u64)
            },
            &snapshot,
            watch
        )
    );
    tracing::info!("{}", commit_text(system_commit(), private));
    tracing::info!("memory pools, by pool: {}", pools_text(&snapshot));
    let names = SITE_NAMES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let top: Vec<(String, u64)> = ACCOUNT
        .top_sites(8)
        .into_iter()
        .map(|(i, bytes)| {
            let at = match names.get(usize::from(i) - 1) {
                Some(&(f, l)) if usize::from(i) < SITES - 1 => format!("{}:{l}", short(f)),
                _ => "more places".to_owned(),
            };
            (at, bytes)
        })
        .collect();
    tracing::info!(
        "memory pools, the places that asked for most now: {}",
        sites_text(&top)
    );
    let [grew, count] = [MEASURED[0].load(Relaxed), MEASURED[1].load(Relaxed)];
    tracing::info!("{}", commands_text(&snapshot, grew as i64, count));
    let kept = crate::pipeline::kept();
    tracing::info!(
        "memory pools, the pipeline library: its file {} MB mapped (its last save wrote {} MB), {} shader containers {} MB and {} translations {} MB kept in memory",
        mb(kept[4]),
        mb(kept[5]),
        kept[0],
        mb(kept[1]),
        kept[2],
        mb(kept[3])
    );
    let extra = EXTRA.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for source in extra {
        if let Some(line) = source() {
            tracing::info!("{line}");
        }
    }
    if let Some((at, private, left, s)) = watch.news() {
        tracing::info!(
            "memory pools at the process's highest commit so far ({} MB at {at} s, the PC had {} MB left then), with {} command allocators and {} lists alive: {}",
            mb(*private),
            mb(*left),
            s.allocators[0],
            s.lists[0],
            pools_text(s)
        );
    }
}

/// The last part of a file's path, from `src/`.
fn short(file: &str) -> String {
    let file = file.replace('\\', "/");
    file.rsplit_once("/src/")
        .map_or(file.clone(), |(_, rest)| rest.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heap(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
        D3D12_HEAP_PROPERTIES {
            Type: kind,
            ..Default::default()
        }
    }

    fn buffer(width: u64) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: width,
            ..Default::default()
        }
    }

    fn texture(flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Flags: flags,
            ..Default::default()
        }
    }

    /// The card's memory is told from the PC's by the heap.
    #[test]
    fn places_follow_the_heap() {
        assert_eq!(place_of(&heap(D3D12_HEAP_TYPE_DEFAULT)), Place::Card);
        assert_eq!(place_of(&heap(D3D12_HEAP_TYPE_GPU_UPLOAD)), Place::Card);
        assert_eq!(place_of(&heap(D3D12_HEAP_TYPE_UPLOAD)), Place::Pc);
        assert_eq!(place_of(&heap(D3D12_HEAP_TYPE_READBACK)), Place::Pc);
        let custom = |pool| D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            MemoryPoolPreference: pool,
            ..Default::default()
        };
        assert_eq!(place_of(&custom(D3D12_MEMORY_POOL_L0)), Place::Pc);
        assert_eq!(place_of(&custom(D3D12_MEMORY_POOL_L1)), Place::Card);
    }

    /// Shader-visible descriptor heaps are counted as the card's.
    #[test]
    fn descriptor_heaps_are_the_cards_when_shader_visible() {
        assert_eq!(
            descriptors_place(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE),
            Place::Card
        );
        assert_eq!(
            descriptors_place(D3D12_DESCRIPTOR_HEAP_FLAG_NONE),
            Place::Pc
        );
    }

    /// A buffer is placed on 64 KiB; an empty one takes one step.
    #[test]
    fn buffers_take_whole_steps() {
        assert_eq!(buffer_bytes(0), 65536);
        assert_eq!(buffer_bytes(1), 65536);
        assert_eq!(buffer_bytes(65536), 65536);
        assert_eq!(buffer_bytes(65537), 131_072);
        assert_eq!(
            buffer_bytes(2_187_000_000),
            2_187_000_000u64.next_multiple_of(65536)
        );
    }

    /// The file of the code that asked says what a buffer is for, with
    /// either kind of slash; files not named are `Other`.
    #[test]
    fn files_name_their_pool() {
        assert_eq!(
            pool_for_file("crates/miranda-gpu/src/shadow.rs"),
            Pool::TitleCopies
        );
        assert_eq!(
            pool_for_file("crates\\miranda-gpu\\src\\shadow.rs"),
            Pool::TitleCopies
        );
        assert_eq!(
            pool_for_file("crates/miranda-gpu/src/host/send.rs"),
            Pool::Send
        );
        assert_eq!(
            pool_for_file("crates/miranda-gpu/src/texture/ahead.rs"),
            Pool::Textures
        );
        assert_eq!(
            pool_for_file("crates/miranda-gpu/src/ahead.rs"),
            Pool::TitleCopies
        );
        assert_eq!(
            pool_for_file("crates/miranda-gpu/src/pool.rs"),
            Pool::Blocks
        );
        assert_eq!(pool_for_file("crates/miranda-gpu/src/host.rs"), Pool::Other);
        // A name that only ends alike is not the file.
        assert_eq!(pool_for_file("crates/other/src/notshadow.rs"), Pool::Other);
    }

    /// Textures by their flags, buffers by heap and file.
    #[test]
    fn resources_name_their_pool() {
        let target = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
        let depth = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        let none = D3D12_RESOURCE_FLAG_NONE;
        let default = heap(D3D12_HEAP_TYPE_DEFAULT);
        assert_eq!(
            pool_of(&default, &texture(target), "x/src/host.rs"),
            Pool::RenderTargets
        );
        assert_eq!(
            pool_of(&default, &texture(depth), "x/src/host.rs"),
            Pool::RenderTargets
        );
        assert_eq!(
            pool_of(&default, &texture(none), "x/src/host.rs"),
            Pool::Textures
        );
        assert_eq!(
            pool_of(
                &heap(D3D12_HEAP_TYPE_READBACK),
                &buffer(64),
                "x/src/shadow.rs"
            ),
            Pool::ReadBack
        );
        let upload = heap(D3D12_HEAP_TYPE_UPLOAD);
        assert_eq!(pool_of(&upload, &buffer(64), "x/src/host.rs"), Pool::Upload);
        assert_eq!(
            pool_of(&upload, &buffer(64), "x/src/host/send.rs"),
            Pool::Send
        );
        assert_eq!(pool_of(&upload, &buffer(64), "x/src/pool.rs"), Pool::Blocks);
        assert_eq!(
            pool_of(&default, &buffer(64), "x/src/shadow.rs"),
            Pool::TitleCopies
        );
        assert_eq!(pool_of(&default, &buffer(64), "x/src/host.rs"), Pool::Other);
    }

    /// Bytes alive go up with what is made and down with what is gone, the
    /// most is kept, and what was made stays counted.
    #[test]
    fn the_account_counts_live_peak_and_made() {
        let account = Account::new();
        account.made(Pool::Send, Place::Pc, 100, 1);
        account.made(Pool::Send, Place::Pc, 300, 2);
        account.gone(Pool::Send, Place::Pc, 100, 1);
        account.made(Pool::Send, Place::Pc, 50, 1);
        let s = account.snapshot();
        let c = s.cells[Pool::Send as usize][Place::Pc as usize];
        assert_eq!(
            c,
            Cell {
                live: 350,
                peak: 400,
                objects: 2,
                made: 3,
                made_bytes: 450
            },
            "live 300+50, most 400, two alive, three made"
        );
        // Other places and pools stay empty.
        assert_eq!(
            s.cells[Pool::Send as usize][Place::Card as usize],
            Cell::default()
        );
        assert_eq!(s.place_live(Place::Pc), 350);
        assert_eq!(s.place_live(Place::Card), 0);
    }

    /// The places holding most come first, and those that gave all back go.
    #[test]
    fn the_biggest_places_are_listed() {
        let account = Account::new();
        account.made(Pool::Other, Place::Pc, 10, 3);
        account.made(Pool::Other, Place::Pc, 30, 4);
        account.made(Pool::Other, Place::Pc, 20, 5);
        account.gone(Pool::Other, Place::Pc, 20, 5);
        assert_eq!(account.top_sites(8), vec![(4, 30), (3, 10)]);
        assert_eq!(account.top_sites(1), vec![(4, 30)]);
    }

    /// A place is a number, the same for the same file and line.
    #[test]
    fn a_place_has_one_number() {
        fn here() -> u16 {
            site(Location::caller())
        }
        let a = here();
        assert_ne!(a, 0);
        assert_eq!(a, here());
        let other = site(Location::caller());
        assert_ne!(a, other, "another line is another place");
    }

    /// The tag is a COM object: what it counted is taken off when its last
    /// reference goes, not before.
    #[test]
    fn a_tag_gives_its_bytes_back_when_released() {
        let account: &'static Account = Box::leak(Box::new(Account::new()));
        account.made(Pool::Textures, Place::Card, 4096, 0);
        let made = Box::into_raw(Box::new(Tag {
            methods: &TAG_METHODS.0,
            references: AtomicU32::new(1),
            account,
            what: What::Memory {
                pool: Pool::Textures,
                place: Place::Card,
                bytes: 4096,
                site: 0,
            },
        }));
        // SAFETY: a COM object of ours with one reference, which `object` owns.
        let object = unsafe { IUnknown::from_raw(made.cast()) };
        let again = object.clone();
        let live = || account.snapshot().cells[Pool::Textures as usize][Place::Card as usize];
        drop(object);
        assert_eq!(live().live, 4096, "one reference is left");
        drop(again);
        assert_eq!(
            (live().live, live().objects),
            (0, 0),
            "the last reference took it off"
        );
        assert_eq!(live().made_bytes, 4096, "what was made stays in the count");
    }

    /// Allocators and lists are counted alive and made.
    #[test]
    fn commands_are_counted_alive_and_made() {
        let account = Account::new();
        account.command(false, true);
        account.command(false, true);
        account.command(true, true);
        account.command(false, false);
        let s = account.snapshot();
        assert_eq!((s.allocators, s.lists), ([1, 2], [1, 1]));
    }

    #[test]
    fn the_commit_line_gives_the_systems_figures_beside_the_process_s() {
        let line = commit_text(Some([30 << 30, 40 << 30, 35 << 30]), 25 << 30);
        for part in [
            "the system has 30720 MB committed of a limit of 40960 MB, 10240 MB left",
            "the most it has had since it started is 35840 MB",
            "the process's own figure is 25600 MB (PagefileUsage",
            "does not count the commit of mapped sections",
        ] {
            assert!(line.contains(part), "{part}: {line}");
        }
        // Over the limit by a rounding: left is 0, not a wrapped number.
        assert!(commit_text(Some([5 << 30, 4 << 30, 5 << 30]), 0).contains("0 MB left"));
        assert!(commit_text(None, 1 << 30).contains("the system's commit is not known"));
    }

    /// The call works on this PC: some commit, under the limit.
    #[test]
    fn the_system_commit_is_there() {
        let [total, limit, peak] = system_commit().expect("GetPerformanceInfo");
        assert!(total > 0 && total <= limit && total <= peak.max(total), "{total} {limit} {peak}");
    }

    /// The allocator line divides the growth by the makings, and is safe
    /// when there are none.
    #[test]
    fn the_allocator_line_divides_by_the_makings() {
        let s = Snapshot {
            allocators: [3, 4],
            lists: [2, 4],
            ..Default::default()
        };
        let line = commands_text(&s, 4 << 20, 2);
        assert!(
            line.contains("3 alive of 4 made, 2 lists alive of 4 made"),
            "{line}"
        );
        assert!(line.contains("grew 4 MB over 2 makings"), "{line}");
        assert!(line.contains("(2.00 MB each"), "{line}");
        assert!(commands_text(&s, 0, 0).contains("(0.00 MB each"));
    }

    /// On the host's device: allocators and lists made are counted alive
    /// until the host destroys them. Skipped without a device.
    #[test]
    fn allocators_and_lists_of_the_device_are_counted_while_they_live() {
        let Some(host) = crate::host::host() else {
            return;
        };
        let account: &'static Account = Box::leak(Box::new(Account::new()));
        // SAFETY: plain creation of objects of our own.
        let (a, l) = unsafe {
            let a: ID3D12CommandAllocator = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("an allocator");
            let l: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)
                .expect("a list");
            (a, l)
        };
        attach(&a, account, What::Allocator);
        attach(&l, account, What::List);
        let s = account.snapshot();
        assert_eq!((s.allocators, s.lists), ([1, 1], [1, 1]));
        drop(l);
        drop(a);
        let s = account.snapshot();
        assert_eq!(
            (s.allocators, s.lists),
            ([0, 1], [0, 1]),
            "gone: none alive, one made"
        );
    }

    /// The watch keeps the highest commit with the account of that moment
    /// (asked for only then), the least left, and tells a peak once.
    #[test]
    fn the_watch_keeps_the_peak_and_what_the_pools_held_then() {
        let mut watch = Watch::default();
        let mut asked = 0;
        let mut snapshot = |bytes: u64| {
            asked += 1;
            let mut s = Snapshot::default();
            s.cells[0][1].live = bytes;
            s
        };
        watch.look(1, 10, 100, || snapshot(1));
        watch.look(2, 30, 80, || snapshot(2));
        watch.look(3, 20, 90, || snapshot(3));
        watch.look(4, 25, 5, || snapshot(4));
        assert_eq!(asked, 2, "the account is read at a new peak only");
        let peak = watch.peak.as_ref().expect("a peak");
        assert_eq!(
            (peak.0, peak.1, peak.2, peak.3.cells[0][1].live),
            (2, 30, 80, 2)
        );
        assert_eq!(watch.least_left, Some((4, 5)));
        assert!(watch.news().is_some());
        assert!(watch.news().is_none(), "the same peak is told once");
        watch.look(5, 31, 70, Snapshot::default);
        assert!(watch.news().is_some(), "a higher one is told");
    }

    /// The lines say what is named and what is not.
    #[test]
    fn the_lines_say_what_is_in_no_pool() {
        let mut s = Snapshot::default();
        s.cells[Pool::TitleCopies as usize][Place::Card as usize] = Cell {
            live: 3 << 30,
            peak: 4 << 30,
            objects: 2,
            made: 5,
            made_bytes: 0,
        };
        s.cells[Pool::Send as usize][Place::Pc as usize] = Cell {
            live: 1 << 30,
            peak: 2 << 30,
            objects: 1,
            made: 9,
            made_bytes: 0,
        };
        let pools = pools_text(&s);
        assert!(
            pools.contains("title memory copies: card 3072 MB (most 4096, 2 alive, 5 made)"),
            "{pools}"
        );
        assert!(
            pools.contains("send: PC 1024 MB (most 2048, 1 alive, 9 made)"),
            "{pools}"
        );
        assert!(
            !pools.contains("textures"),
            "empty pools are left out: {pools}"
        );
        let totals = totals_text(
            &Process {
                private: 30 << 30,
                left: 2 << 30,
                card: Some([10 << 30, 24 << 30, 1 << 30]),
                heap: None,
            },
            &s,
            &Watch::default(),
        );
        let with_heap = totals_text(
            &Process {
                private: 30 << 30,
                left: 2 << 30,
                card: None,
                heap: Some(5 << 30),
            },
            &s,
            &Watch::default(),
        );
        assert!(
            with_heap.contains("5120 MB of the Rust heap, and 24576 MB more"),
            "{with_heap}"
        );
        assert!(totals.contains("30720 MB committed"), "{totals}");
        assert!(totals.contains("2048 MB left to commit"), "{totals}");
        assert!(
            totals.contains("the pools name 1024 MB of the PC's memory, so 29696 MB"),
            "{totals}"
        );
        assert!(
            totals.contains("10240 MB in use of a budget of 24576 MB"),
            "{totals}"
        );
        assert!(
            totals.contains("name 3072 MB, so 7168 MB are in no pool"),
            "{totals}"
        );
        assert_eq!(pools_text(&Snapshot::default()), "nothing made yet");
        assert_eq!(sites_text(&[]), "none");
        assert_eq!(
            sites_text(&[("host.rs:10".into(), 5 << 20)]),
            "host.rs:10 5 MB"
        );
    }

    /// On the host's device: a committed buffer and a texture are counted
    /// in the pool and place their heap and flags say, with the bytes the
    /// host says, and are taken off when the host destroys them. Skipped
    /// without a device.
    #[test]
    fn resources_of_the_device_are_counted_while_they_live() {
        let Some(host) = crate::host::host() else {
            return;
        };
        let account: &'static Account = Box::leak(Box::new(Account::new()));
        let upload = heap(D3D12_HEAP_TYPE_UPLOAD);
        let default = heap(D3D12_HEAP_TYPE_DEFAULT);
        let wide = D3D12_RESOURCE_DESC {
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..buffer((1 << 20) + 1)
        };
        let target = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 256,
            Height: 256,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let make = |heap: &D3D12_HEAP_PROPERTIES, desc: &D3D12_RESOURCE_DESC, state| {
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation of resources of our own.
            unsafe {
                host.device
                    .CreateCommittedResource(
                        heap,
                        D3D12_HEAP_FLAG_NONE,
                        desc,
                        state,
                        None,
                        &mut made,
                    )
                    .expect("a resource");
            }
            made.expect("a resource")
        };
        let buffer = make(&upload, &wide, D3D12_RESOURCE_STATE_GENERIC_READ);
        let texture = make(&default, &target, D3D12_RESOURCE_STATE_COMMON);
        let here = Location::caller();
        committed_in(
            account,
            &buffer,
            &upload,
            &wide,
            pool_of(&upload, &wide, "x/src/host.rs"),
            here,
        );
        committed_in(
            account,
            &texture,
            &default,
            &target,
            pool_of(&default, &target, "x/src/host.rs"),
            here,
        );
        let s = account.snapshot();
        let b = s.cells[Pool::Upload as usize][Place::Pc as usize];
        assert_eq!(
            (b.live, b.objects),
            (buffer_bytes((1 << 20) + 1), 1),
            "a buffer of 1 MiB and a byte takes 1 MiB and 64 KiB"
        );
        let t = s.cells[Pool::RenderTargets as usize][Place::Card as usize];
        assert!(
            t.live >= 256 * 256 * 4 && t.objects == 1,
            "a target of 256x256x4 bytes at least: {t:?}"
        );
        drop(buffer);
        drop(texture);
        let s = account.snapshot();
        assert_eq!(
            s.place_live(Place::Pc) + s.place_live(Place::Card),
            0,
            "the host's destroying them took both off"
        );
        assert_eq!(s.cells[Pool::Upload as usize][Place::Pc as usize].made, 1);
    }

    /// The file the compiler gives a call is of the form the table of files
    /// expects (a path with `src` in it), so the table finds this file.
    #[test]
    fn the_compilers_file_names_are_those_of_the_table() {
        let file = Location::caller().file();
        assert_eq!(short(file), "memacct.rs", "{file}");
        assert!(
            file.replace('\\', "/").ends_with("/src/memacct.rs"),
            "{file}"
        );
    }

    /// Paths are shortened from `src/`.
    #[test]
    fn paths_are_shortened() {
        assert_eq!(
            short("crates\\miranda-gpu\\src\\host\\send.rs"),
            "host/send.rs"
        );
        assert_eq!(short("lib.rs"), "lib.rs");
    }
}
