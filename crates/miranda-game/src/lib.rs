//! Everything specific to the title: its container formats, build
//! identities, and the hooks we place in its code (located by per-build
//! offsets or byte-pattern signatures). What may and may not be stored here
//! is defined in docs/asset-policy.md.

pub mod mouse;
pub mod prompts;
pub mod sgd5;

/// The local player pointer, shared by the pause flags and the seat read.
const LOCAL_PLAYER: u32 = 0x0ab5_6e38;

/// A specific build of the title executable we know how to run.
#[derive(Debug, Clone, Copy)]
pub struct KnownBuild {
    /// Our own label, e.g. "1.0.0 retail".
    pub label: &'static str,
    /// BLAKE3 of the original executable, hex.
    pub blake3: &'static str,
    /// Changes to its code made before it is mapped.
    pub patches: &'static [CodePatch],
    /// Where the hook that draws key caps into the button prompts goes
    /// (`prompts::hook`).
    pub key_prompts: prompts::HookOffsets,
    /// Where the title keeps its pause flags (read only, for MOUSE AND KEYBOARD).
    pub pause: PauseOffsets,
    /// Where the title keeps the tables the player's seat in a vehicle is read from (read only,
    /// `MIRANDA_KEYBOARD_DRIVING=1`, which only logs it for now).
    pub seat: SeatOffsets,
    /// Where the title keeps its own count of its stream pool, if known
    /// (read for the memory line `MIRANDA_MEMORY_POOLS=1` logs).
    pub stream_pool: Option<StreamPoolCounts>,
    /// The two functions of the title's pager that hand pool memory out and take it back
    /// (`MIRANDA_POOL_HOOK_COUNT=1` counts their calls).
    pub pool_map_calls: Option<PoolMapCalls>,
    /// What the mouse reads and calls in the title's menus (`MIRANDA_UI_MOUSE=1`).
    pub ui_mouse: mouse::UiMouseOffsets,
}

/// A function of the title: where it starts, from the image's base, and its first
/// bytes, which are compared with the image before it is hooked.
#[derive(Debug, Clone, Copy)]
pub struct TitleFunction {
    pub rva: u32,
    pub expect: &'static [u8],
}

/// The pager's calls with `(commands, map)`, `map` a resource map: a count of virtual
/// chunks at +0, of physical chunks at +1, then 24-byte chunks from +16, each
/// `{source, destination, size}` as u64s. Taken from another review of this build, not
/// yet checked here: the memory line `MIRANDA_POOL_HOOK_COUNT=1` adds says whether what
/// the calls hand out and take back fits the title's own count of the pool.
#[derive(Debug, Clone, Copy)]
pub struct PoolMapCalls {
    /// Gives each chunk of the map its memory (the destination, written in the map).
    pub alloc: TitleFunction,
    /// Takes the map's chunks back.
    pub free: TitleFunction,
}

/// Offsets from the image's base of the title's pause flags: a byte each for the
/// player's, a menu's and the system's pause, four bytes for another pause, and the
/// 8-byte local player pointer (zero on start screens).
#[derive(Debug, Clone, Copy)]
pub struct PauseOffsets {
    pub user_pause: u32,
    pub menu_pause: u32,
    pub system_pause: u32,
    pub extra_pause: u32,
    pub local_player: u32,
}

/// Offsets from the image's base of the globals the player's seat is read from: the local
/// player pointer, the peds' component table (a u32 stride, a u16 map and the pools, as
/// three words), the ped pool (and a second place the same pool is kept), and the registry of
/// per-entity-type component tables (0x238 bytes an entry). Taken from another review of this
/// build, not yet checked here: `MIRANDA_KEYBOARD_DRIVING=1` logs what they give so that it
/// can be compared with what the player sits in.
#[derive(Debug, Clone, Copy)]
pub struct SeatOffsets {
    pub local_player: u32,
    pub ped_comp_stride: u32,
    pub ped_comp_map: u32,
    pub ped_comp_pools: u32,
    pub ped_pool: u32,
    pub entity_pool_ped: u32,
    pub comp_registry: u32,
    /// Bytes of the registry to check as data: its entries up to the vehicles' (type 2).
    pub comp_registry_len: u32,
}

/// Offsets from the image base of three 8-byte counters of the title's
/// stream pool (the pool its pager hands texture and mesh pages out of):
/// bytes used, its budget, and the most used. Taken from another review of
/// this build's data, not yet checked here: the memory line prints the raw
/// values and says when they look wrong.
#[derive(Debug, Clone, Copy)]
pub struct StreamPoolCounts {
    pub used: u32,
    pub budget: u32,
    pub peak: u32,
}

/// A change to title code: at `rva`, the bytes `expect` (a short signature
/// checked before anything is written) become `write`, our own code.
#[derive(Debug, Clone, Copy)]
pub struct CodePatch {
    /// Our name for it, as logged.
    pub name: &'static str,
    pub rva: u32,
    pub expect: &'static [u8],
    pub write: &'static [u8],
}

/// `mov eax, 6; ret`: the upscaler a Series X uses.
const UPSCALER_6: &[u8] = &[0xb8, 0x06, 0x00, 0x00, 0x00, 0xc3];

/// Builds we support.
pub const KNOWN_BUILDS: &[KnownBuild] = &[KnownBuild {
    label: "Xbox Series master",
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    stream_pool: Some(StreamPoolCounts { used: 0x98d_26d8, budget: 0x9c3_e060, peak: 0x75d_db98 }),
    // Both begin with pushes: four (r14, rsi, rdi, rbx) and three (r15, r14, r13).
    pool_map_calls: Some(PoolMapCalls {
        alloc: TitleFunction { rva: 0x14_c640, expect: &[0x41, 0x56, 0x56, 0x57, 0x53] },
        free: TitleFunction { rva: 0x4f8_ed40, expect: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55] },
    }),
    // The title picks its upscaler by console: on a Series S with the
    // FidelityFX upscaler's capability, FSR 4 (type 7), else its own
    // (type 6, as on a Series X). Both functions that make the choice
    // return 6, so a Series S runs its own render profile with its own
    // upscaler. (From another fork's #798, where FSR 4's frames were
    // black with `--console series-s`.) On this tree FSR 4 runs, through
    // the translator, and costs: in the prologue's cell (RTX 3090 Ti,
    // 4,300 to 4,700 draws a frame) a median of 28.5 frames a second with
    // it against 30.9 without, 88 against 38 MB a frame of title memory
    // copied for the card and 21.6 against 0.8 MB a frame copied back.
    // Not applied when the title's FidelityFX path is asked for (DLSS,
    // frame generation, `MIRANDA_FSR_PATH`: `miranda run` says so).
    patches: &[
        CodePatch {
            name: "upscaler choice",
            rva: 0x7e_93f0,
            expect: &[0x48, 0x83, 0xec, 0x28, 0x80, 0x3d],
            write: UPSCALER_6,
        },
        CodePatch {
            name: "upscaler choice (the per-frame copy)",
            rva: 0x540_0190,
            expect: &[0x48, 0x83, 0xec, 0x28, 0x48, 0x8b],
            write: UPSCALER_6,
        },
    ],
    key_prompts: prompts::HookOffsets {
        movie_address_builder: prompts::PointerOffset(0x62f_3388),
        string_assign: prompts::CodeOffset(0xeb_ba60),
    },
    pause: PauseOffsets {
        user_pause: 0x0abb_e2e0,
        menu_pause: 0x0abb_e2e1,
        system_pause: 0x0744_6278,
        extra_pause: 0x0745_3ed0,
        local_player: LOCAL_PLAYER,
    },
    seat: SeatOffsets {
        local_player: LOCAL_PLAYER,
        ped_comp_stride: 0x0abb_eecc,
        ped_comp_map: 0x0abb_eed8,
        ped_comp_pools: 0x0abb_eee8,
        ped_pool: 0x0abb_6918,
        entity_pool_ped: 0x0abb_e7d8,
        comp_registry: 0x0abb_f3b0,
        // Entries 0 to 2: the seat read takes the vehicles' (type 2), at 2 * 0x238.
        comp_registry_len: 3 * 0x238,
    },
    ui_mouse: mouse::UI_MOUSE,
}];

/// Looks up a build by the BLAKE3 hash of its executable.
pub fn identify(blake3_hex: &str) -> Option<&'static KnownBuild> {
    KNOWN_BUILDS
        .iter()
        .find(|b| b.blake3.eq_ignore_ascii_case(blake3_hex))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_builds_are_well_formed() {
        for build in KNOWN_BUILDS {
            assert_eq!(build.blake3.len(), 64);
            assert!(build.blake3.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(
                identify(&build.blake3.to_uppercase()).map(|b| b.label),
                Some(build.label)
            );
            let seat = build.seat;
            assert_eq!(seat.ped_comp_stride % 4, 0, "a u32 lies on 4");
            for at in [
                seat.ped_comp_map,
                seat.ped_comp_pools,
                seat.ped_pool,
                seat.entity_pool_ped,
                seat.comp_registry,
            ] {
                assert_eq!(at % 8, 0, "the seat tables lie on 8 ({at:#x})");
            }
            assert_eq!(seat.local_player, build.pause.local_player);
            assert!(seat.comp_registry_len >= 3 * 0x238);
            if let Some(pool) = build.stream_pool {
                for at in [pool.used, pool.budget, pool.peak] {
                    assert_eq!(at % 8, 0, "a counter of 8 bytes lies on 8");
                }
            }
            if let Some(calls) = build.pool_map_calls {
                for f in [calls.alloc, calls.free] {
                    // Whole instructions of five bytes or more, the most a hook can displace.
                    assert!((5..=19).contains(&f.expect.len()), "{:#x}", f.rva);
                }
                assert_ne!(calls.alloc.rva, calls.free.rva);
            }
            for patch in build.patches {
                assert!(!patch.write.is_empty(), "{}", patch.name);
                assert_eq!(patch.expect.len(), patch.write.len(), "{}", patch.name);
            }
        }
        assert!(identify("00").is_none());
    }
}
