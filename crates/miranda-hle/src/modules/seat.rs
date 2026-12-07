//! Where the local player sits: on foot, driving, a passenger, or at the controls of an
//! aircraft, read from the title's own entity tables. With
//! `MIRANDA_KEYBOARD_DRIVING=1` (on by itself with mouse and keyboard, `MIRANDA_MNK=1`;
//! `=0` turns it off) one line is logged for each change, and the latest reading is kept
//! for the keyboard's driving layout ([`current`], [`driving_layout_wanted`], used by `mnk`);
//! nothing else in the layer reads or acts on it.
//!
//! The tables, their offsets and the layout of what they point to are those of one known
//! build, handed over by the runner (`miranda_game::KnownBuild::seat`) only after the
//! executable's hash matched; other builds leave this off. They were measured in another
//! fork and are not yet checked here: the log is how they get checked, against what the
//! player sits in.
//!
//! Every read is made through the kernel (`ReadProcessMemory` on this process), which
//! reports a page that is not there instead of faulting, and every pointer is checked for
//! its shape before it is followed. A check that fails is a read failure: it is counted, the
//! read gives up (`Reading::Unreadable`), and the title is never touched. Nothing is allocated
//! or waited for in a poll (the line is formatted when the seat changed, which is rare).

use std::fmt;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::pause;

/// How often the seat is read when the switch is on (the input poll runs every 8 ms; most
/// of its calls return at once). A guess: about as often as a player can change seats.
const EVERY: Duration = Duration::from_millis(50);

/// Checks inside the ped's vehicle lookup that failed and were taken as "on foot", as the
/// other fork does (on foot is also the safe answer for anything that acts on the seat): the
/// ped's vehicle component, its second (fallback) component, and an "in a vehicle" mark with
/// no vehicle that checks out. Counted, and shown on each logged change.
static SOFT_MISSES: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
const MISS_VEHICLE_COMP: usize = 0;
const MISS_ALT_COMP: usize = 1;
const MISS_MARK_WITHOUT_VEHICLE: usize = 2;

/// The step of the last read that gave up (`Reading::Unreadable`), for its log line.
static FAILED_AT: AtomicU8 = AtomicU8::new(0);
const STEPS: [&str; 5] = [
    "the local player pointer",
    "the player's handle",
    "the player's entity type",
    "the vehicle's seat table",
    "the driver seat's ped",
];

fn soft_miss(which: usize) {
    SOFT_MISSES[which].fetch_add(1, Ordering::Relaxed);
}

fn failed_at(step: u8) {
    FAILED_AT.store(step, Ordering::Relaxed);
}

/// What to add to a logged change: where the last failure was, and the soft misses so far.
fn diagnostics(reading: Reading) -> String {
    let n = |i: usize| SOFT_MISSES[i].load(Ordering::Relaxed);
    let at = if reading == Reading::Unreadable {
        let step = usize::from(FAILED_AT.load(Ordering::Relaxed)).min(STEPS.len() - 1);
        format!("; gave up at {}", STEPS[step])
    } else {
        String::new()
    };
    format!(
        "{at}; taken as on foot so far: vehicle component {}, fallback component {}, in-vehicle mark without a vehicle {}",
        n(MISS_VEHICLE_COMP),
        n(MISS_ALT_COMP),
        n(MISS_MARK_WITHOUT_VEHICLE)
    )
}

/// Whether the seat is logged: `MIRANDA_KEYBOARD_DRIVING=1` turns it on and any other value
/// off; unset, it follows mouse and keyboard (`MIRANDA_MNK=1`), whose vehicle keys need it.
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        decide(
            std::env::var_os("MIRANDA_KEYBOARD_DRIVING").as_deref(),
            std::env::var_os("MIRANDA_MNK").as_deref(),
        )
    })
}

/// [`wanted`] from the two switches' values.
fn decide(driving: Option<&std::ffi::OsStr>, mnk: Option<&std::ffi::OsStr>) -> bool {
    match driving {
        Some(value) => value == "1",
        None => mnk.is_some_and(|v| v == "1"),
    }
}

/// Offsets from the image's base of the title's globals (`miranda_game::SeatOffsets`).
#[derive(Debug, Clone, Copy)]
pub struct Offsets {
    pub local_player: u32,
    pub ped_comp_stride: u32,
    pub ped_comp_map: u32,
    pub ped_comp_pools: u32,
    pub ped_pool: u32,
    pub entity_pool_ped: u32,
    pub comp_registry: u32,
}

// What is known of the title's objects, from another fork's measurements of this build
// (1.0.2.1); none of it checked here yet.
/// An entity's type byte, and its handle (a u32: the index in the low 17 bits, the type above).
const ENTITY_TYPE_AT: u64 = 0x30;
const ENTITY_HANDLE_AT: u64 = 0x9c;
const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const HANDLE_INDEX: u32 = 0x0001_ffff;
const HANDLE_TYPE: u32 = 0x003e_0000;
const HANDLE_PED: u32 = 0x0006_0000;
const HANDLE_VEHICLE: u32 = 0x0004_0000;
/// A ped's component tables: the one that says a vehicle is entered (flags u32 at +0x10, bit
/// 0x20; the vehicle at +0x898), and a second place (a byte at +0xdb2, bit 1; the vehicle at
/// +0xda0) tried when the first says no.
const PED_COMP_VEHICLE: u64 = 0x47;
const PED_COMP_VEHICLE_FLAGS: u64 = 0x10;
const PED_IN_VEHICLE_BIT: u32 = 0x20;
const PED_COMP_VEHICLE_AT: u64 = 0x898;
const PED_COMP_ALT: u64 = 0x46;
const PED_ALT_FLAG_AT: u64 = 0xdb2;
const PED_ALT_VEHICLE_AT: u64 = 0xda0;
/// The registry of components by entity type: 0x238 bytes an entry, in it a u32 stride (+0x14),
/// the component map (+0x20) and pools (+0x30), and the slot of the seat component (a byte at
/// +0x77, 0xff for none). The seat component's seat table starts at +0x40: a byte, the driver's
/// seat, and the peds' references by seat from +0x44 (a u32 each, 16 seats).
const REGISTRY_ENTRY: u64 = 0x238;
const REGISTRY_STRIDE_AT: u64 = 0x14;
const REGISTRY_MAP_AT: u64 = 0x20;
const REGISTRY_POOLS_AT: u64 = 0x30;
const REGISTRY_SEAT_SLOT_AT: u64 = 0x77;
const SEAT_TABLE_AT: u64 = 0x40;
const SEAT_REFS_AT: u64 = 0x44;
const SEATS: u8 = 0x10;
/// The ped pool: storage (u64 at +0), element size (u32 at +8), a flags array (u64 at +0x28)
/// and the occupied mask (u32 at +0x30). A reference matches a slot when the flag has the whole
/// mask and the same generation bits.
const POOL_ELEM_SIZE_AT: u64 = 0x08;
const POOL_FLAGS_AT: u64 = 0x28;
const POOL_MASK_AT: u64 = 0x30;
const POOL_FLAG_GENERATION: u32 = 0x07fe_0000;
const REF_GENERATION: u32 = 0xfffe_0000;
/// A vehicle's model info (a pointer at +0x20): `(byte at +0x99) & 7 == 5` for a vehicle's, and
/// the vehicle's type, a u32 at +0x1dc.
const VEHICLE_MODEL_AT: u64 = 0x20;
const MODEL_KIND_AT: u64 = 0x99;
const MODEL_KIND_MASK: u8 = 0x07;
const MODEL_KIND_VEHICLE: u8 = 5;
const MODEL_TYPE_AT: u64 = 0x1dc;

/// Where the player sits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Seat {
    /// On foot (or in no vehicle the title says).
    #[default]
    None,
    Driver,
    /// The driver's seat of an aircraft.
    AircraftPilot,
    Passenger,
}

/// What the vehicle is, from its model's type (1 plane, 5 helicopter and 6 blimp are
/// aircraft; 0 a car; 7 and 8 bikes; 9 to 11 boats; the others, 2 to 4 and 12 and up, are
/// left as `Other`: the title's numbers, not named here yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VehicleKind {
    Car,
    Bike,
    Boat,
    Aircraft,
    Other,
    /// The model could not be read (counted as a read failure).
    Unknown,
}

impl VehicleKind {
    /// The kind of the title's vehicle type number.
    pub fn from_type(vehicle_type: u32) -> Self {
        match vehicle_type {
            0 => Self::Car,
            1 | 5 | 6 => Self::Aircraft,
            7 | 8 => Self::Bike,
            9..=11 => Self::Boat,
            _ => Self::Other,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Car => "car",
            Self::Bike => "bike",
            Self::Boat => "boat",
            Self::Aircraft => "aircraft",
            Self::Other => "other vehicle",
            Self::Unknown => "vehicle not readable",
        }
    }
}

/// What one read of the title found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// No local player yet (start screens).
    NoPlayer,
    /// Paused or in a menu: not read, as the title's own input is not read then.
    Paused,
    OnFoot,
    InVehicle {
        /// `Driver`, `AircraftPilot` or `Passenger`.
        seat: Seat,
        kind: VehicleKind,
        /// The title's vehicle type number, when its model could be read.
        vehicle_type: Option<u32>,
    },
    /// A pointer did not check out (or a page was not there): counted, nothing guessed.
    Unreadable,
}

impl Reading {
    /// The seat, `Seat::None` whenever the title did not say clearly (paused, unreadable): what
    /// a caller that acts on it takes.
    pub fn seat(self) -> Seat {
        match self {
            Self::InVehicle { seat, .. } => seat,
            _ => Seat::None,
        }
    }

    fn failed(self) -> bool {
        matches!(
            self,
            Self::Unreadable
                | Self::InVehicle {
                    kind: VehicleKind::Unknown,
                    ..
                }
        )
    }
}

impl fmt::Display for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::NoPlayer => f.write_str("seat: no player yet"),
            Self::Paused => f.write_str("seat: paused (not read)"),
            Self::OnFoot => f.write_str("seat: on foot"),
            Self::Unreadable => f.write_str("seat: unreadable (a pointer did not check out)"),
            Self::InVehicle {
                seat,
                kind,
                vehicle_type,
            } => {
                let who = match seat {
                    Seat::Passenger => "passenger",
                    Seat::AircraftPilot => "pilot",
                    _ => "driver",
                };
                write!(f, "seat: {who} ({})", kind.word())?;
                if let Some(t) = vehicle_type {
                    write!(f, ", vehicle type {t}")?;
                }
                Ok(())
            }
        }
    }
}

/// Logs a line for each change of the reading, and counts the reads that failed.
#[derive(Debug, Default)]
pub struct Tracker {
    last: Option<Reading>,
    failures: u64,
}

impl Tracker {
    pub const fn new() -> Self {
        Self {
            last: None,
            failures: 0,
        }
    }

    /// Reads that failed so far (each poll that did counts once).
    pub fn failures(&self) -> u64 {
        self.failures
    }

    /// Takes a reading; the line to log when it differs from the last one (the first
    /// reading always is).
    pub fn note(&mut self, now: Reading) -> Option<String> {
        if now.failed() {
            self.failures += 1;
        }
        if self.last == Some(now) {
            return None;
        }
        self.last = Some(now);
        Some(format!("{now}; read failures so far {}", self.failures))
    }
}

/// Memory to read: the process's own, or a fake in tests.
trait Mem {
    /// Fills `out` from `at`; false (nothing promised about `out`) if any byte is not there.
    fn read(&self, at: u64, out: &mut [u8]) -> bool;
}

/// This process, through the kernel: a page that is not mapped fails the read.
struct Process;

impl Mem for Process {
    fn read(&self, at: u64, out: &mut [u8]) -> bool {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
            use windows_sys::Win32::System::Threading::GetCurrentProcess;
            let Ok(at) = usize::try_from(at) else {
                return false;
            };
            let mut done = 0;
            // SAFETY: `out` is writable memory of its length; the kernel checks the source.
            let ok = unsafe {
                ReadProcessMemory(
                    GetCurrentProcess(),
                    at as *const _,
                    out.as_mut_ptr().cast(),
                    out.len(),
                    &mut done,
                )
            };
            ok != 0 && done == out.len()
        }
        #[cfg(not(windows))]
        {
            let _ = (at, out);
            false
        }
    }
}

/// A check that failed or a page that was not there.
struct Fail;
type R<T> = Result<T, Fail>;

fn bytes<const N: usize>(m: &impl Mem, at: u64) -> R<[u8; N]> {
    let mut out = [0; N];
    if at != 0 && m.read(at, &mut out) {
        Ok(out)
    } else {
        Err(Fail)
    }
}

fn u8_at(m: &impl Mem, at: u64) -> R<u8> {
    bytes::<1>(m, at).map(|b| b[0])
}

fn u16_at(m: &impl Mem, at: u64) -> R<u16> {
    bytes(m, at).map(u16::from_le_bytes)
}

fn u32_at(m: &impl Mem, at: u64) -> R<u32> {
    bytes(m, at).map(u32::from_le_bytes)
}

fn u64_at(m: &impl Mem, at: u64) -> R<u64> {
    bytes(m, at).map(u64::from_le_bytes)
}

/// `at + by`, a failure on overflow.
fn plus(at: u64, by: u64) -> R<u64> {
    at.checked_add(by).ok_or(Fail)
}

/// A pointer to heap memory by its shape: in the low half of the address space, aligned to 4
/// and not near zero. (Only its shape: whether it is mapped is the read's to say.)
fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && at & 3 == 0
}

/// [`ptr_ok`] for an array of u16.
fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && at & 1 == 0
}

fn checked_ptr(at: u64) -> R<u64> {
    if ptr_ok(at) { Ok(at) } else { Err(Fail) }
}

/// The title's tables, read through `M` from an image at `base`.
struct Reader<'a, M: Mem> {
    m: &'a M,
    base: u64,
    o: Offsets,
}

impl<M: Mem> Reader<'_, M> {
    fn global(&self, rva: u32) -> R<u64> {
        plus(self.base, u64::from(rva))
    }

    /// The component `comp` of entity `index` from a (stride, map, pools) table: `None` when
    /// the entity has none.
    fn component(
        &self,
        index: u32,
        stride: u32,
        map: u64,
        pools: u64,
        comp: u64,
    ) -> R<Option<u64>> {
        if index == HANDLE_INDEX || !(1..=512).contains(&stride) || comp >= u64::from(stride) {
            return Err(Fail);
        }
        if !ptr_ok_u16(map) || !ptr_ok(pools) {
            return Err(Fail);
        }
        let slot_at = plus(map, (u64::from(index) * u64::from(stride) + comp) * 2)?;
        let slot = u16_at(self.m, slot_at)?;
        if slot == 0xffff {
            return Ok(None);
        }
        let pool = plus(pools, comp * 16)?;
        let first = checked_ptr(u64_at(self.m, pool)?)?;
        let size = u64_at(self.m, plus(pool, 8)?)?;
        if !(1..=0x4_0000).contains(&size) {
            return Err(Fail);
        }
        let at = plus(first, u64::from(slot).checked_mul(size).ok_or(Fail)?)?;
        Ok(Some(checked_ptr(at)?))
    }

    /// A ped's component `comp`.
    fn ped_component(&self, handle: u32, comp: u64) -> R<Option<u64>> {
        if handle & HANDLE_TYPE != HANDLE_PED {
            return Err(Fail);
        }
        let stride = u32_at(self.m, self.global(self.o.ped_comp_stride)?)?;
        let map = u64_at(self.m, self.global(self.o.ped_comp_map)?)?;
        let pools = u64_at(self.m, self.global(self.o.ped_comp_pools)?)?;
        self.component(handle & HANDLE_INDEX, stride, map, pools, comp)
    }

    /// The vehicle the ped is in, `None` on foot. Only a player that is not a ped fails; a
    /// check inside the lookup that fails is taken as on foot and counted (`SOFT_MISSES`).
    fn vehicle_of(&self, player: u64, handle: u32) -> R<Option<u64>> {
        failed_at(2);
        if u8_at(self.m, plus(player, ENTITY_TYPE_AT)?)? != ENTITY_TYPE_PED {
            return Err(Fail);
        }
        let mut marked = false;
        match self.in_vehicle_comp(handle) {
            Ok((true, Some(vehicle))) => return Ok(Some(vehicle)),
            Ok((mark, None)) => marked |= mark,
            Ok((false, Some(_))) => {}
            Err(Fail) => soft_miss(MISS_VEHICLE_COMP),
        }
        match self.in_vehicle_alt(handle) {
            Ok((true, Some(vehicle))) => return Ok(Some(vehicle)),
            Ok((mark, None)) => marked |= mark,
            Ok((false, Some(_))) => {}
            Err(Fail) => soft_miss(MISS_ALT_COMP),
        }
        if marked {
            soft_miss(MISS_MARK_WITHOUT_VEHICLE);
        }
        Ok(None)
    }

    /// The ped's vehicle component: (its in-vehicle bit, the vehicle when it checks out).
    fn in_vehicle_comp(&self, handle: u32) -> R<(bool, Option<u64>)> {
        let Some(comp) = self.ped_component(handle, PED_COMP_VEHICLE)? else {
            return Ok((false, None));
        };
        let flags = u32_at(self.m, plus(comp, PED_COMP_VEHICLE_FLAGS)?)?;
        if flags & PED_IN_VEHICLE_BIT == 0 {
            return Ok((false, None));
        }
        let vehicle = u64_at(self.m, plus(comp, PED_COMP_VEHICLE_AT)?)?;
        Ok((true, self.is_vehicle(vehicle)?.then_some(vehicle)))
    }

    /// The ped's fallback component: (its flag, the vehicle when it checks out).
    fn in_vehicle_alt(&self, handle: u32) -> R<(bool, Option<u64>)> {
        let Some(comp) = self.ped_component(handle, PED_COMP_ALT)? else {
            return Ok((false, None));
        };
        if u8_at(self.m, plus(comp, PED_ALT_FLAG_AT)?)? & 1 == 0 {
            return Ok((false, None));
        }
        let vehicle = u64_at(self.m, plus(comp, PED_ALT_VEHICLE_AT)?)?;
        Ok((true, self.is_vehicle(vehicle)?.then_some(vehicle)))
    }

    /// Whether `at` is a vehicle (by shape, then by its type byte).
    fn is_vehicle(&self, at: u64) -> R<bool> {
        if !ptr_ok(at) {
            return Ok(false);
        }
        Ok(u8_at(self.m, plus(at, ENTITY_TYPE_AT)?)? == ENTITY_TYPE_VEHICLE)
    }

    /// The vehicle's seat component.
    fn seat_component(&self, vehicle_handle: u32) -> R<u64> {
        if vehicle_handle & HANDLE_TYPE != HANDLE_VEHICLE {
            return Err(Fail);
        }
        let kind = u64::from((vehicle_handle >> 17) & 0x1f);
        let entry = plus(self.global(self.o.comp_registry)?, kind * REGISTRY_ENTRY)?;
        let stride = u32_at(self.m, plus(entry, REGISTRY_STRIDE_AT)?)?;
        let slot = u8_at(self.m, plus(entry, REGISTRY_SEAT_SLOT_AT)?)?;
        let map = u64_at(self.m, plus(entry, REGISTRY_MAP_AT)?)?;
        let pools = u64_at(self.m, plus(entry, REGISTRY_POOLS_AT)?)?;
        if slot == 0xff {
            return Err(Fail);
        }
        self.component(
            vehicle_handle & HANDLE_INDEX,
            stride,
            map,
            pools,
            u64::from(slot),
        )?
        .ok_or(Fail)
    }

    /// The ped a reference (a u32 of the seat table) names, `None` for an empty seat or one
    /// that is stale or not a ped's.
    fn ped_of_ref(&self, reference: u32) -> R<Option<u64>> {
        let index = reference & HANDLE_INDEX;
        if index == HANDLE_INDEX {
            return Ok(None);
        }
        let mut pool = u64_at(self.m, self.global(self.o.ped_pool)?)?;
        if !ptr_ok(pool) {
            pool = u64_at(self.m, self.global(self.o.entity_pool_ped)?)?;
        }
        let pool = checked_ptr(pool)?;
        let storage = checked_ptr(u64_at(self.m, pool)?)?;
        let size = u64::from(u32_at(self.m, plus(pool, POOL_ELEM_SIZE_AT)?)?);
        let flags = checked_ptr(u64_at(self.m, plus(pool, POOL_FLAGS_AT)?)?)?;
        let mask = u32_at(self.m, plus(pool, POOL_MASK_AT)?)?;
        if mask == 0 || !(1..=0x4_0000).contains(&size) {
            return Err(Fail);
        }
        let flag = u32_at(self.m, plus(flags, u64::from(index) * 4)?)?;
        if flag & mask != mask || flag & POOL_FLAG_GENERATION != reference & REF_GENERATION {
            return Ok(None);
        }
        let ped = plus(storage, u64::from(index) * size)?;
        if ptr_ok(ped) && u8_at(self.m, plus(ped, ENTITY_TYPE_AT)?)? == ENTITY_TYPE_PED {
            Ok(Some(ped))
        } else {
            Ok(None)
        }
    }

    /// Whether `player` is the one in the vehicle's driver seat.
    fn drives(&self, vehicle: u64, player: u64) -> R<bool> {
        let handle = u32_at(self.m, plus(vehicle, ENTITY_HANDLE_AT)?)?;
        let table = plus(self.seat_component(handle)?, SEAT_TABLE_AT)?;
        let driver_seat = u8_at(self.m, table)?;
        // (A seat number out of range: no driver seat, so not the driver. A guess.)
        if driver_seat >= SEATS {
            return Ok(false);
        }
        let reference = u32_at(
            self.m,
            plus(table, SEAT_REFS_AT + u64::from(driver_seat) * 4)?,
        )?;
        failed_at(4);
        Ok(self.ped_of_ref(reference)? == Some(player))
    }

    /// The vehicle's type number, from its model.
    fn vehicle_type(&self, vehicle: u64) -> R<u32> {
        // (The other fork cleared the low 4 bits here before reading; the pointer was checked
        // as aligned to 4 only. Kept as it was, until checked.)
        let vehicle = vehicle & !0x0f;
        let model = checked_ptr(u64_at(self.m, plus(vehicle, VEHICLE_MODEL_AT)?)?)?;
        if u8_at(self.m, plus(model, MODEL_KIND_AT)?)? & MODEL_KIND_MASK != MODEL_KIND_VEHICLE {
            return Err(Fail);
        }
        u32_at(self.m, plus(model, MODEL_TYPE_AT)?)
    }

    fn player(&self, player: u64) -> R<Reading> {
        failed_at(1);
        let player = checked_ptr(player)?;
        let handle = u32_at(self.m, plus(player, ENTITY_HANDLE_AT)?)?;
        let Some(vehicle) = self.vehicle_of(player, handle)? else {
            return Ok(Reading::OnFoot);
        };
        failed_at(3);
        let driver = self.drives(vehicle, player)?;
        // A model that cannot be read leaves the kind unknown (and counted): the seat is still
        // known, and is taken as a driver's, not a pilot's.
        let (kind, vehicle_type) = match self.vehicle_type(vehicle) {
            Ok(t) => (VehicleKind::from_type(t), Some(t)),
            Err(Fail) => (VehicleKind::Unknown, None),
        };
        let seat = match (driver, kind) {
            (false, _) => Seat::Passenger,
            (true, VehicleKind::Aircraft) => Seat::AircraftPilot,
            (true, _) => Seat::Driver,
        };
        Ok(Reading::InVehicle {
            seat,
            kind,
            vehicle_type,
        })
    }
}

/// One reading of the title at `base`: the pause flags first (`None`: not known, then read
/// anyway), then the player.
fn take_reading(m: &impl Mem, base: u64, o: Offsets, flags: Option<pause::Flags>) -> Reading {
    if let Some(flags) = flags {
        if !flags.player {
            return Reading::NoPlayer;
        }
        if flags.paused() {
            return Reading::Paused;
        }
    }
    let reader = Reader { m, base, o };
    failed_at(0);
    let player = reader.global(o.local_player).and_then(|at| u64_at(m, at));
    match player {
        Ok(0) => Reading::NoPlayer,
        Ok(player) => reader.player(player).unwrap_or(Reading::Unreadable),
        Err(Fail) => Reading::Unreadable,
    }
}

/// The latest reading, for [`current`]: the seat in the high byte and the vehicle kind in the
/// low one (codes of [`pack`]).
static LATEST: AtomicU32 = AtomicU32::new(0);
/// When [`LATEST`] was read, in milliseconds since the first poll plus one; 0 before any.
static LATEST_AT_MS: AtomicU64 = AtomicU64::new(0);
static EPOCH: OnceLock<Instant> = OnceLock::new();

/// A reading older than this is not trusted ([`current_at`]): the poll stopped (a hang, the
/// check gone), so the player is taken as on foot.
const STALE_MS: u64 = 500;

fn pack(seat: Seat, kind: VehicleKind) -> u32 {
    let seat = match seat {
        Seat::None => 0,
        Seat::Driver => 1,
        Seat::AircraftPilot => 2,
        Seat::Passenger => 3,
    };
    let kind = match kind {
        VehicleKind::Car => 0,
        VehicleKind::Bike => 1,
        VehicleKind::Boat => 2,
        VehicleKind::Aircraft => 3,
        VehicleKind::Other => 4,
        VehicleKind::Unknown => 5,
    };
    seat << 8 | kind
}

fn unpack(v: u32) -> (Seat, VehicleKind) {
    let seat = match v >> 8 {
        1 => Seat::Driver,
        2 => Seat::AircraftPilot,
        3 => Seat::Passenger,
        _ => Seat::None,
    };
    let kind = match v & 0xff {
        0 => VehicleKind::Car,
        1 => VehicleKind::Bike,
        2 => VehicleKind::Boat,
        3 => VehicleKind::Aircraft,
        4 => VehicleKind::Other,
        _ => VehicleKind::Unknown,
    };
    (seat, kind)
}

/// Keeps `reading` as the latest one (the kind is `Unknown` when not in a vehicle).
fn publish(reading: Reading) {
    let epoch = *EPOCH.get_or_init(Instant::now);
    let (seat, kind) = match reading {
        Reading::InVehicle { seat, kind, .. } => (seat, kind),
        _ => (Seat::None, VehicleKind::Unknown),
    };
    LATEST.store(pack(seat, kind), Ordering::Relaxed);
    LATEST_AT_MS.store(epoch.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
}

/// Where the player sits now, with the vehicle's kind: `None` when the check is off (the
/// switch, an unknown build) or has not read for [`STALE_MS`], which is on foot; paused,
/// unreadable and no-player readings are on foot too (`Seat::None`).
pub fn current() -> Option<(Seat, VehicleKind)> {
    if !wanted() {
        return None;
    }
    let at = LATEST_AT_MS.load(Ordering::Relaxed);
    let now = EPOCH.get()?.elapsed().as_millis() as u64 + 1;
    current_at(LATEST.load(Ordering::Relaxed), at, now)
}

/// [`current`] from the stored reading, when it was read and the time now (both in the same
/// milliseconds).
fn current_at(latest: u32, at_ms: u64, now_ms: u64) -> Option<(Seat, VehicleKind)> {
    (at_ms != 0 && now_ms.saturating_sub(at_ms) <= STALE_MS).then(|| unpack(latest))
}

/// Whether a seat takes the driving key layout: the driver's seat of a vehicle that is not an
/// aircraft, and not one whose kind could not be read. A passenger, an aircraft's pilot and
/// on foot keep the normal keys.
pub fn layout_for(seat: Seat, kind: VehicleKind) -> bool {
    seat == Seat::Driver && !matches!(kind, VehicleKind::Aircraft | VehicleKind::Unknown)
}

/// Whether the keyboard's driving layout (`mnk`) applies by the seat read alone: the switch
/// is on, the reading is fresh and [`layout_for`] it. (The manual override is `mnk`'s.)
pub fn driving_layout_wanted() -> bool {
    current().is_some_and(|(seat, kind)| layout_for(seat, kind))
}

struct Active {
    base: u64,
    offsets: Offsets,
    started: Instant,
    /// Milliseconds since `started` before which the next poll is not due.
    next_ms: AtomicU64,
    tracker: Mutex<Tracker>,
}

static ACTIVE: OnceLock<Active> = OnceLock::new();

/// Starts logging the seat of the build `label`, whose image is at `base`. Called once, before
/// the title runs, with the offsets of the build the hash matched.
///
/// # Safety
///
/// `base` is the mapped image of the build `offsets` belong to. (Reads are made through the
/// kernel and fail on an unmapped page, so a wrong offset gives read failures, not a fault.)
pub unsafe fn install(base: usize, offsets: Offsets, label: &str) {
    let active = Active {
        base: base as u64,
        offsets,
        started: Instant::now(),
        next_ms: AtomicU64::new(0),
        tracker: Mutex::new(Tracker::new()),
    };
    if ACTIVE.set(active).is_ok() {
        tracing::info!(
            "seat: the check is on (MIRANDA_KEYBOARD_DRIVING=1) for build {label}: read every {} ms from the title's tables, logged on each change; with mouse and keyboard on, a driver of a car, bike or boat gets the driving key layout",
            EVERY.as_millis()
        );
    }
}

/// Logs that the check is off though asked for, and why (an unknown build, offsets not in the
/// image's data).
pub fn not_installed(why: &str) {
    tracing::info!("seat: the check is off (MIRANDA_KEYBOARD_DRIVING=1 asked for it): {why}");
}

/// Reads the seat if one is due and logs it when it changed. Called often (from the input
/// poll); returns at once when the check is off or not due.
pub fn poll() {
    let Some(active) = ACTIVE.get() else { return };
    let ms = active.started.elapsed().as_millis() as u64;
    if ms < active.next_ms.load(Ordering::Relaxed) {
        return;
    }
    active
        .next_ms
        .store(ms + EVERY.as_millis() as u64, Ordering::Relaxed);
    let reading = take_reading(&Process, active.base, active.offsets, pause::flags());
    publish(reading);
    // (Not waited for: a poll on another thread at the same moment skips its note.)
    let Ok(mut tracker) = active.tracker.try_lock() else {
        return;
    };
    if let Some(line) = tracker.note(reading) {
        tracing::info!("{line}{}", diagnostics(reading));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Sparse fake memory: a read fails if any byte of it was not written.
    #[derive(Default)]
    struct Fake(BTreeMap<u64, u8>);

    impl Mem for Fake {
        fn read(&self, at: u64, out: &mut [u8]) -> bool {
            for (i, b) in out.iter_mut().enumerate() {
                match self.0.get(&(at + i as u64)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    impl Fake {
        fn put(&mut self, at: u64, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(at + i as u64, *b);
            }
        }
        fn u8(&mut self, at: u64, v: u8) {
            self.put(at, &[v]);
        }
        fn u16(&mut self, at: u64, v: u16) {
            self.put(at, &v.to_le_bytes());
        }
        fn u32(&mut self, at: u64, v: u32) {
            self.put(at, &v.to_le_bytes());
        }
        fn u64(&mut self, at: u64, v: u64) {
            self.put(at, &v.to_le_bytes());
        }
    }

    const BASE: u64 = 0x1000_0000;
    const O: Offsets = Offsets {
        local_player: 0x100,
        ped_comp_stride: 0x108,
        ped_comp_map: 0x110,
        ped_comp_pools: 0x118,
        ped_pool: 0x120,
        entity_pool_ped: 0x128,
        comp_registry: 0x1000,
    };
    // The player is ped slot 5; the vehicle is vehicle slot 3.
    const PLAYER: u64 = 0x6100_0000 + 5 * 0x800;
    const OTHER_PED: u64 = 0x6100_0000 + 6 * 0x800;
    const PLAYER_HANDLE: u32 = HANDLE_PED | 5;
    const VEHICLE: u64 = 0x4000_0000;
    const VEHICLE_HANDLE: u32 = HANDLE_VEHICLE | 3;
    const MODEL: u64 = 0x7000_0000;

    /// What the fake world holds, for the cases below.
    #[derive(Clone, Copy)]
    struct World {
        in_vehicle: bool,
        /// The reference in the driver's seat.
        driver_ref: u32,
        vehicle_type: u32,
        model_ok: bool,
    }

    const DRIVING: World = World {
        in_vehicle: true,
        driver_ref: HANDLE_PED | 5,
        vehicle_type: 0,
        model_ok: true,
    };

    fn world(w: World) -> Fake {
        let mut m = Fake::default();
        let at = |rva: u32| BASE + u64::from(rva);
        m.u64(at(O.local_player), PLAYER);
        // The ped component table: stride 0x50, comp 0x47 in slot 2 of its pool, comp 0x46 absent.
        m.u32(at(O.ped_comp_stride), 0x50);
        m.u64(at(O.ped_comp_map), 0x3000_0000);
        m.u64(at(O.ped_comp_pools), 0x3100_0000);
        m.u16(0x3000_0000 + (5 * 0x50 + 0x47) * 2, 2);
        m.u16(0x3000_0000 + (5 * 0x50 + 0x46) * 2, 0xffff);
        m.u64(0x3100_0000 + 0x47 * 16, 0x3200_0000);
        m.u64(0x3100_0000 + 0x47 * 16 + 8, 0x1000);
        let comp = 0x3200_0000 + 2 * 0x1000;
        m.u32(
            comp + PED_COMP_VEHICLE_FLAGS,
            if w.in_vehicle { PED_IN_VEHICLE_BIT } else { 0 },
        );
        m.u64(comp + PED_COMP_VEHICLE_AT, VEHICLE);
        // The player, the other ped and the vehicle.
        for (ped, handle) in [(PLAYER, PLAYER_HANDLE), (OTHER_PED, HANDLE_PED | 6)] {
            m.u8(ped + ENTITY_TYPE_AT, ENTITY_TYPE_PED);
            m.u32(ped + ENTITY_HANDLE_AT, handle);
        }
        m.u8(VEHICLE + ENTITY_TYPE_AT, ENTITY_TYPE_VEHICLE);
        m.u32(VEHICLE + ENTITY_HANDLE_AT, VEHICLE_HANDLE);
        m.u64(VEHICLE + VEHICLE_MODEL_AT, MODEL);
        if w.model_ok {
            m.u8(MODEL + MODEL_KIND_AT, 0x0d);
            m.u32(MODEL + MODEL_TYPE_AT, w.vehicle_type);
        }
        // The registry's entry for vehicles: stride 0x20, the seat component's slot 5, a map and pools.
        let entry = at(O.comp_registry) + 2 * REGISTRY_ENTRY;
        m.u32(entry + REGISTRY_STRIDE_AT, 0x20);
        m.u8(entry + REGISTRY_SEAT_SLOT_AT, 5);
        m.u64(entry + REGISTRY_MAP_AT, 0x5000_0000);
        m.u64(entry + REGISTRY_POOLS_AT, 0x5100_0000);
        m.u16(0x5000_0000 + (3 * 0x20 + 5) * 2, 1);
        m.u64(0x5100_0000 + 5 * 16, 0x5200_0000);
        m.u64(0x5100_0000 + 5 * 16 + 8, 0x400);
        let table = 0x5200_0000 + 0x400 + SEAT_TABLE_AT;
        m.u8(table, 0);
        m.u32(table + SEAT_REFS_AT, w.driver_ref);
        // The ped pool: slots 5 and 6 are occupied.
        m.u64(at(O.ped_pool), 0x6000_0000);
        m.u64(0x6000_0000, 0x6100_0000);
        m.u32(0x6000_0000 + POOL_ELEM_SIZE_AT, 0x800);
        m.u64(0x6000_0000 + POOL_FLAGS_AT, 0x6200_0000);
        m.u32(0x6000_0000 + POOL_MASK_AT, 0x80);
        for slot in [5u64, 6] {
            m.u32(0x6200_0000 + slot * 4, 0x80 | HANDLE_PED);
        }
        m
    }

    fn read(m: &Fake) -> Reading {
        take_reading(m, BASE, O, None)
    }

    fn vehicle(seat: Seat, kind: VehicleKind, t: u32) -> Reading {
        Reading::InVehicle {
            seat,
            kind,
            vehicle_type: Some(t),
        }
    }

    #[test]
    fn a_player_in_the_drivers_seat_drives_what_the_model_says() {
        for (t, seat, kind) in [
            (0, Seat::Driver, VehicleKind::Car),
            (7, Seat::Driver, VehicleKind::Bike),
            (10, Seat::Driver, VehicleKind::Boat),
            (5, Seat::AircraftPilot, VehicleKind::Aircraft),
            (1, Seat::AircraftPilot, VehicleKind::Aircraft),
            (3, Seat::Driver, VehicleKind::Other),
        ] {
            let m = world(World {
                vehicle_type: t,
                ..DRIVING
            });
            assert_eq!(read(&m), vehicle(seat, kind, t), "type {t}");
        }
    }

    #[test]
    fn another_ped_or_none_in_the_drivers_seat_makes_a_passenger() {
        for driver_ref in [HANDLE_PED | 6, HANDLE_INDEX, HANDLE_INDEX | HANDLE_PED] {
            let m = world(World {
                driver_ref,
                ..DRIVING
            });
            assert_eq!(
                read(&m),
                vehicle(Seat::Passenger, VehicleKind::Car, 0),
                "{driver_ref:#x}"
            );
        }
        // A heli's passenger is no pilot.
        let m = world(World {
            driver_ref: HANDLE_PED | 6,
            vehicle_type: 5,
            ..DRIVING
        });
        assert_eq!(read(&m).seat(), Seat::Passenger);
    }

    #[test]
    fn a_stale_reference_is_not_the_player() {
        // The seat's reference has another generation than the pool slot's.
        let m = world(World {
            driver_ref: HANDLE_PED | 5 | 0x0200_0000,
            ..DRIVING
        });
        assert_eq!(read(&m).seat(), Seat::Passenger);
    }

    #[test]
    fn a_player_without_the_vehicle_bit_is_on_foot() {
        let m = world(World {
            in_vehicle: false,
            ..DRIVING
        });
        assert_eq!(read(&m), Reading::OnFoot);
        assert_eq!(read(&m).seat(), Seat::None);
    }

    #[test]
    fn the_second_component_finds_a_vehicle_the_first_does_not() {
        let mut m = world(World {
            in_vehicle: false,
            ..DRIVING
        });
        m.u16(0x3000_0000 + (5 * 0x50 + 0x46) * 2, 1);
        m.u64(0x3100_0000 + 0x46 * 16, 0x3300_0000);
        m.u64(0x3100_0000 + 0x46 * 16 + 8, 0x1000);
        let comp = 0x3300_0000 + 0x1000;
        m.u8(comp + PED_ALT_FLAG_AT, 1);
        m.u64(comp + PED_ALT_VEHICLE_AT, VEHICLE);
        assert_eq!(read(&m), vehicle(Seat::Driver, VehicleKind::Car, 0));
    }

    #[test]
    fn a_vehicle_that_does_not_check_out_is_on_foot_and_a_broken_seat_table_a_failure() {
        // Inside the ped's vehicle lookup a failed check is taken as on foot (and counted):
        // the bit says entered, but the pointer is not a vehicle.
        let mut m = world(DRIVING);
        m.u8(VEHICLE + ENTITY_TYPE_AT, 9);
        let marks = SOFT_MISSES[MISS_MARK_WITHOUT_VEHICLE].load(Ordering::Relaxed);
        assert_eq!(read(&m), Reading::OnFoot);
        assert!(SOFT_MISSES[MISS_MARK_WITHOUT_VEHICLE].load(Ordering::Relaxed) > marks);
        // The ped component table's pointer of the wrong shape.
        let mut m = world(DRIVING);
        m.u64(BASE + u64::from(O.ped_comp_map), 0x1);
        assert_eq!(read(&m), Reading::OnFoot);
        // Past the lookup, a failed check gives up instead of guessing:
        // A page that is not there (the seat table).
        let mut m = world(DRIVING);
        for at in 0x5200_0440..0x5200_0450 {
            m.0.remove(&at);
        }
        assert_eq!(read(&m), Reading::Unreadable);
        // The registry has no seat component for vehicles.
        let mut m = world(DRIVING);
        m.u8(
            BASE + u64::from(O.comp_registry) + 2 * REGISTRY_ENTRY + REGISTRY_SEAT_SLOT_AT,
            0xff,
        );
        assert_eq!(read(&m), Reading::Unreadable);
        // A local player that is not a ped.
        let mut m = world(DRIVING);
        m.u8(PLAYER + ENTITY_TYPE_AT, 2);
        assert_eq!(read(&m), Reading::Unreadable);
        // A ped component stride out of range: inside the lookup, so on foot.
        let mut m = world(DRIVING);
        m.u32(BASE + u64::from(O.ped_comp_stride), 0);
        assert_eq!(read(&m), Reading::OnFoot);
        // Nothing mapped at all.
        assert_eq!(read(&Fake::default()), Reading::Unreadable);
    }

    #[test]
    fn a_model_that_does_not_read_leaves_the_kind_unknown_and_the_seat_known() {
        let m = world(World {
            model_ok: false,
            ..DRIVING
        });
        let r = read(&m);
        assert_eq!(
            r,
            Reading::InVehicle {
                seat: Seat::Driver,
                kind: VehicleKind::Unknown,
                vehicle_type: None
            }
        );
        assert!(r.failed());
        // A model that is not a vehicle's.
        let mut m = world(DRIVING);
        m.u8(MODEL + MODEL_KIND_AT, 0x0a);
        assert!(read(&m).failed());
    }

    #[test]
    fn no_player_and_paused_are_not_read() {
        let m = world(DRIVING);
        let flags = |user, player| {
            Some(pause::Flags {
                user,
                player,
                ..Default::default()
            })
        };
        assert_eq!(
            take_reading(&m, BASE, O, flags(false, false)),
            Reading::NoPlayer
        );
        assert_eq!(
            take_reading(&m, BASE, O, flags(true, true)),
            Reading::Paused
        );
        assert_eq!(
            take_reading(&m, BASE, O, flags(false, true)),
            vehicle(Seat::Driver, VehicleKind::Car, 0)
        );
        // Even with no memory at all, the pause is answered first, without a read.
        assert_eq!(
            take_reading(&Fake::default(), BASE, O, flags(true, true)),
            Reading::Paused
        );
        // A zero local player pointer with no flags known.
        let mut m = world(DRIVING);
        m.u64(BASE + u64::from(O.local_player), 0);
        assert_eq!(read(&m), Reading::NoPlayer);
    }

    #[test]
    fn pointers_are_checked_for_their_shape() {
        assert!(ptr_ok(0x1_0000) && ptr_ok(0x7fff_ffff_fff8));
        for bad in [
            0,
            0x8,
            0xffff,
            0x1_0002,
            0x1_0001,
            0x8000_0000_0000,
            u64::MAX,
        ] {
            assert!(!ptr_ok(bad), "{bad:#x}");
        }
        assert!(ptr_ok_u16(0x1_0002) && !ptr_ok_u16(0x1_0001) && !ptr_ok_u16(0x100));
        assert!(plus(u64::MAX, 1).is_err());
    }

    #[test]
    fn the_vehicle_type_numbers_map_to_kinds() {
        use VehicleKind::*;
        let kinds: Vec<_> = (0..14).map(VehicleKind::from_type).collect();
        assert_eq!(
            kinds,
            [
                Car, Aircraft, Other, Other, Other, Aircraft, Aircraft, Bike, Bike, Boat, Boat,
                Boat, Other, Other
            ]
        );
        assert_eq!(VehicleKind::from_type(u32::MAX), Other);
    }

    #[test]
    fn only_a_change_is_logged_and_each_failed_read_is_counted() {
        let mut t = Tracker::new();
        let driving = vehicle(Seat::Driver, VehicleKind::Car, 0);
        assert_eq!(
            t.note(Reading::OnFoot).as_deref(),
            Some("seat: on foot; read failures so far 0")
        );
        assert_eq!(t.note(Reading::OnFoot), None);
        assert_eq!(
            t.note(driving).as_deref(),
            Some("seat: driver (car), vehicle type 0; read failures so far 0")
        );
        assert_eq!(t.note(driving), None);
        assert!(
            t.note(Reading::Unreadable)
                .unwrap()
                .ends_with("read failures so far 1")
        );
        // Counted at every poll, logged only once.
        assert_eq!(t.note(Reading::Unreadable), None);
        assert_eq!(t.failures(), 2);
        assert!(t.note(driving).unwrap().ends_with("read failures so far 2"));
        // An unknown kind counts as a failure too.
        let unknown = Reading::InVehicle {
            seat: Seat::Passenger,
            kind: VehicleKind::Unknown,
            vehicle_type: None,
        };
        assert_eq!(
            t.note(unknown).as_deref(),
            Some("seat: passenger (vehicle not readable); read failures so far 3")
        );
        // The same seat in another kind of vehicle is a change.
        assert!(
            t.note(vehicle(Seat::Passenger, VehicleKind::Boat, 9))
                .is_some()
        );
        assert_eq!(
            t.note(Reading::Paused).as_deref(),
            Some("seat: paused (not read); read failures so far 3")
        );
    }

    #[test]
    fn the_lines_name_each_seat() {
        let line = |seat, kind, t| vehicle(seat, kind, t).to_string();
        assert_eq!(
            line(Seat::AircraftPilot, VehicleKind::Aircraft, 5),
            "seat: pilot (aircraft), vehicle type 5"
        );
        assert_eq!(
            line(Seat::Passenger, VehicleKind::Car, 0),
            "seat: passenger (car), vehicle type 0"
        );
        assert_eq!(Reading::NoPlayer.to_string(), "seat: no player yet");
    }

    #[test]
    fn driving_follows_mouse_and_keyboard_unless_set() {
        use std::ffi::OsStr;
        let (one, zero) = (Some(OsStr::new("1")), Some(OsStr::new("0")));
        assert!(decide(None, one));
        assert!(!decide(None, None));
        assert!(!decide(None, zero));
        assert!(decide(one, None));
        assert!(!decide(zero, one));
    }

    #[test]
    fn the_driving_layout_is_for_a_driver_of_a_ground_or_water_vehicle() {
        use VehicleKind::*;
        for kind in [Car, Bike, Boat, Other] {
            assert!(layout_for(Seat::Driver, kind), "{kind:?}");
        }
        // Aircraft, a kind that could not be read, passengers, pilots and on foot: no.
        assert!(!layout_for(Seat::Driver, Aircraft));
        assert!(!layout_for(Seat::Driver, Unknown));
        assert!(!layout_for(Seat::AircraftPilot, Aircraft));
        assert!(!layout_for(Seat::AircraftPilot, Other));
        assert!(!layout_for(Seat::Passenger, Car));
        assert!(!layout_for(Seat::None, Car));
    }

    #[test]
    fn a_stored_reading_comes_back_and_goes_stale() {
        use VehicleKind::*;
        for seat in [
            Seat::None,
            Seat::Driver,
            Seat::AircraftPilot,
            Seat::Passenger,
        ] {
            for kind in [Car, Bike, Boat, Aircraft, Other, Unknown] {
                assert_eq!(unpack(pack(seat, kind)), (seat, kind));
            }
        }
        let driving = pack(Seat::Driver, Car);
        // Fresh: as read. At the limit still fresh; past it, not trusted.
        assert_eq!(current_at(driving, 1000, 1000), Some((Seat::Driver, Car)));
        assert_eq!(
            current_at(driving, 1000, 1000 + STALE_MS),
            Some((Seat::Driver, Car))
        );
        assert_eq!(current_at(driving, 1000, 1001 + STALE_MS), None);
        // Never read.
        assert_eq!(current_at(driving, 0, 10), None);
    }

    #[test]
    fn a_reading_is_kept_by_seat_and_kind() {
        publish(vehicle(Seat::Driver, VehicleKind::Bike, 8));
        assert_eq!(
            unpack(LATEST.load(Ordering::Relaxed)),
            (Seat::Driver, VehicleKind::Bike)
        );
        publish(Reading::Paused);
        assert_eq!(unpack(LATEST.load(Ordering::Relaxed)).0, Seat::None);
        publish(Reading::Unreadable);
        assert_eq!(unpack(LATEST.load(Ordering::Relaxed)).0, Seat::None);
        publish(Reading::OnFoot);
        assert_eq!(unpack(LATEST.load(Ordering::Relaxed)).0, Seat::None);
    }
}
