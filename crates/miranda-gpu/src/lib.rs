//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

#[cfg(windows)]
mod ahead;
#[cfg(windows)]
mod alias_rt;
#[cfg(windows)]
pub mod blame;
mod ambient;
#[cfg(windows)]
mod bench;
#[cfg(windows)]
mod bury;
#[cfg(windows)]
mod discard;
// In release builds too: F9 captures with MIRANDA_CAPTURE (queue.rs).
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod compose;
pub mod console;
#[cfg(all(windows, feature = "diagnostics"))]
mod copystat;
#[cfg(all(windows, feature = "diagnostics"))]
mod faultbook;
#[cfg(windows)]
mod cores;
pub mod descriptor;
pub mod device;
#[cfg(windows)]
mod draw;
#[cfg(windows)]
pub mod dxr;
pub mod dxgi;
#[cfg(windows)]
mod external;
pub mod fence;
pub mod frame;
#[cfg(all(windows, feature = "diagnostics"))]
mod book;
#[cfg(windows)]
mod gpudetile;
#[cfg(windows)]
mod heap_marks;
#[cfg(windows)]
mod heapcount;
#[cfg(windows)]
mod host;
#[cfg(windows)]
pub mod hitch;
#[cfg(windows)]
mod slow_frames;
/// The F1 settings menu is shown (`host/menu.rs`): the title gets no keyboard meanwhile
/// (read by the input module).
pub static SETTINGS_MENU_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The first pad as the input module last read it, for the F1 menu to be driven by: its buttons
/// (GameInput's bits) in the low 32 bits, the left stick's x and y as signed bytes above them. The
/// input module gives the title an idle pad while the menu is shown.
pub static MENU_PAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The mouse wheel's turns while the F1 menu is open (120 a notch, forward positive), added by
/// the window's procedure and taken by the menu.
pub static MENU_WHEEL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// Stores the first pad for the F1 menu ([`MENU_PAD`]); sticks from -1 to 1.
pub fn set_menu_pad(buttons: u32, x: f32, y: f32) {
    let byte = |v: f32| u64::from((v.clamp(-1.0, 1.0) * 127.0) as i8 as u8);
    let packed = u64::from(buttons) | byte(x) << 32 | byte(y) << 40;
    MENU_PAD.store(packed, std::sync::atomic::Ordering::Relaxed);
}
/// Set when the world is drawn (`bench.rs`, `MIRANDA_WORLD_MOMENT` and the switches that need the
/// moment): the input module stops the keys of `MIRANDA_KEYS_UNTIL_WORLD` then.
pub static WORLD_DRAWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What ends the title the clean way, as a closed window does (`MIRANDA_EXIT_AFTER_WORLD_S`): the
/// lifecycle module sets it when it starts; it is given the switch that asked.
pub static EXIT_HOOK: std::sync::OnceLock<fn(&'static str)> = std::sync::OnceLock::new();
/// Counts the times F1's KEY BINDINGS wrote the mouse and keyboard bindings file: the input
/// module reads the file again when it changes.
pub static MNK_BINDINGS_CHANGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(windows)]
mod indirect;
#[cfg(windows)]
mod hlsl;
mod mesh_rest;
#[cfg(windows)]
mod inplace;
#[cfg(windows)]
mod port;
#[cfg(windows)]
mod land;
#[cfg(windows)]
mod lost;
pub mod list;
pub mod object;
pub mod pipeline;
#[cfg(windows)]
mod picked;
#[cfg(windows)]
mod pool;
#[cfg(all(windows, feature = "diagnostics"))]
mod popwatch;
#[cfg(windows)]
mod primitive;
pub mod query;
pub mod queue;
#[cfg(all(windows, feature = "diagnostics"))]
pub mod replay;
#[cfg(windows)]
mod residency;
pub mod resource;
pub mod save_share;
pub mod root;
#[cfg(windows)]
mod safecopy;
#[cfg(windows)]
mod sampler;
#[cfg(windows)]
mod sampled;
#[cfg(windows)]
pub mod shader_cache;
#[cfg(windows)]
mod memacct;
#[cfg(windows)]
mod memory;
#[cfg(windows)]
mod shadow;
#[cfg(windows)]
mod tiles;
pub mod signature;
#[cfg(windows)]
pub mod streamline;
mod switch;
#[cfg(all(windows, feature = "diagnostics"))]
mod ab;
#[cfg(windows)]
mod tdr;
#[cfg(windows)]
mod texture;
pub mod timeline;
#[cfg(windows)]
pub mod titlewrite;
#[cfg(windows)]
mod upload;
#[cfg(windows)]
mod watch;
#[cfg(windows)]
mod texback;

#[cfg(windows)]
pub use host::on_failure;
pub use host::log_defrag_counters;
/// Reserves the address space for memory shaders read by address; call it
/// first thing, before the process's other allocations can fill [4 GiB, 2^37).
#[cfg(windows)]
pub use upload::reserve_space as reserve_upload_space;

/// Whether `switch` is on now, if it is one of those `MIRANDA_AB` turns on and
/// off while the title runs (`ab`).
#[cfg(all(windows, feature = "diagnostics"))]
pub fn switched(switch: &str) -> Option<bool> {
    ab::pick(switch)
}

/// What the frame is at (`copystat::phase`), for the sampling profiler.
#[cfg(all(windows, feature = "diagnostics"))]
pub fn frame_phase() -> u32 {
    copystat::phase()
}

/// Adds a line to the memory lines `MIRANDA_MEMORY_POOLS=1` logs every five seconds: `source` is
/// called as they are made and returns the line, or nothing (the title's page pool, `miranda-hle`).
#[cfg(windows)]
pub fn use_memory_line(source: fn() -> Option<String>) {
    memacct::add_lines(source);
}

/// Whether the memory lines are logged (`MIRANDA_MEMORY_POOLS=1`).
#[cfg(windows)]
pub fn memory_pools_on() -> bool {
    memacct::on()
}

/// For a run of the title, not for the tools: the process on the cores with the larger
/// last-level cache, where a processor has them on one half (`MIRANDA_CACHE_CORES`).
#[cfg(windows)]
pub fn place_process() {
    cores::place_process();
}

/// For a thread of another crate below the frame's in priority (DirectStorage's): on the
/// half the process was not placed on ([`place_process`]); nothing where it was not.
#[cfg(windows)]
pub fn keep_off_the_frames_cores(what: &str) {
    cores::keep_off_the_frames_cores(what);
}

/// The logical processors [`keep_off_the_frames_cores`] leaves a thread on.
pub fn off_the_frames_cores() -> usize {
    #[cfg(windows)]
    {
        cores::off_the_frames_cores()
    }
    #[cfg(not(windows))]
    {
        std::thread::available_parallelism().map_or(4, |n| n.get())
    }
}

/// Frames the title has begun (its frame waits that ended), for logs.
pub fn frames_begun() -> u64 {
    frame::current()
}
#[cfg(windows)]
pub use cores::title_affinity;
#[cfg(windows)]
pub use inplace::{beside_figures, title_memory_freeing, title_memory_section, title_memory_section_gone, title_memory_view};
#[cfg(windows)]
pub use shadow::title_memory_write_combined;
#[cfg(windows)]
pub use watch::{
    POOL_FAULT_OURS, POOL_FAULT_WRITE, PoolCommit, Remapping, SoftViews, hole_asks, kernel_writing, page_write_notice, soft_view_guards, title_memory_allocated,
    title_memory_freed, title_memory_made_real, title_memory_reading, title_memory_remapped, title_memory_remapping, title_memory_remapping_now,
    title_memory_splitting, title_memory_unmapping, title_memory_written, use_lazy_views, use_pool_commit,
    use_soft_views, writing as kernel_will_write,
};

/// The run ends: writes the summary of `MIRANDA_BENCH_WINDOW` if one is asked for and not yet
/// written (`bench.rs`).
#[cfg(windows)]
pub fn bench_finish() {
    bench::finish();
}

/// Before the process ends: drops what retired objects wait for that
/// (`MIRANDA_BURY_ASIDE`), for two seconds at most.
#[cfg(windows)]
pub fn finish_burying() {
    bury::finish();
}
