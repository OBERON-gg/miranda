//! A probe for native mouse look (`MIRANDA_MOUSE_LOOK_LOG=1`; log only, nothing is
//! patched or hooked).
//!
//! A mouse that turns the camera as the title's own look code does needs a hook on the
//! function that pulls the camera's input each frame. Before one is written, this says
//! whether that function can be found in the image from its first bytes: whether they
//! begin in none, one or many places of the code, and where.

/// Where a signature begins in the code it was searched in.
#[derive(Debug, PartialEq, Eq)]
pub struct Probe {
    /// The first places it begins, as offsets from the image's base (at most `KEPT`).
    pub at: Vec<u32>,
    /// How many places it begins at in all.
    pub total: usize,
}

const KEPT: usize = 4;

impl Probe {
    /// `none`, `once` or `many`.
    pub fn verdict(&self) -> &'static str {
        match self.total {
            0 => "none",
            1 => "once",
            _ => "many",
        }
    }
}

/// Searches `code`, the bytes of the image from the offset `rva`, for `signature`. Each
/// call adds its places to `probe`.
pub fn search(probe: &mut Probe, rva: u32, code: &[u8], signature: &[u8]) {
    let Some((&first, _)) = signature.split_first() else {
        return;
    };
    let mut from = 0;
    while let Some(i) = code[from..].iter().position(|&b| b == first) {
        let at = from + i;
        if code[at..].starts_with(signature) {
            probe.total += 1;
            if probe.at.len() < KEPT {
                probe.at.push(rva.wrapping_add(at as u32));
            }
        }
        from = at + 1;
    }
}

/// The line the log gets: what was found, and whether it is at `known`, the offset the
/// build's table names (`None`: no table for this build).
pub fn describe(probe: &Probe, signature_len: usize, known: Option<u32>) -> String {
    let places: Vec<String> = probe.at.iter().map(|at| format!("title+{at:#x}")).collect();
    let mut line = format!(
        "mouse look probe: the look function's first {signature_len} bytes begin {} ({} place{}{}{})",
        probe.verdict(),
        probe.total,
        if probe.total == 1 { "" } else { "s" },
        if places.is_empty() { "" } else { ": " },
        places.join(", "),
    );
    match known {
        Some(rva) if probe.at.contains(&rva) => {
            line.push_str(&format!("; the table's title+{rva:#x} is among them"))
        }
        Some(rva) => line.push_str(&format!("; the table's title+{rva:#x} is NOT among them")),
        None => line.push_str("; no table for this build"),
    }
    line
}

/// Searches the code sections `(rva, length)` of the image mapped at `base` for `signature`;
/// logs the line [`describe`] makes and returns it.
///
/// # Safety
///
/// Each section is mapped and readable, and stays so for the call.
pub unsafe fn probe_image(
    base: usize,
    sections: &[(u32, u32)],
    signature: &[u8],
    known: Option<u32>,
) -> String {
    let mut probe = Probe {
        at: Vec::new(),
        total: 0,
    };
    for &(rva, len) in sections {
        // SAFETY: by the contract.
        let code =
            unsafe { std::slice::from_raw_parts((base + rva as usize) as *const u8, len as usize) };
        search(&mut probe, rva, code, signature);
    }
    let line = describe(&probe, signature.len(), known);
    tracing::info!("{line}");
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_counts_each_place_and_keeps_the_first_few() {
        let sig = [1u8, 2, 3];
        let mut code = vec![0u8; 100];
        let mut probe = Probe {
            at: vec![],
            total: 0,
        };
        search(&mut probe, 0x1000, &code, &sig);
        assert_eq!((probe.verdict(), probe.total), ("none", 0));
        code[10..13].copy_from_slice(&sig);
        let mut probe = Probe {
            at: vec![],
            total: 0,
        };
        search(&mut probe, 0x1000, &code, &sig);
        assert_eq!((probe.verdict(), probe.at.clone()), ("once", vec![0x100a]));
        for at in [20, 30, 40, 50, 60] {
            code[at..at + 3].copy_from_slice(&sig);
        }
        let mut probe = Probe {
            at: vec![],
            total: 0,
        };
        search(&mut probe, 0x1000, &code, &sig);
        assert_eq!(probe.verdict(), "many");
        assert_eq!(probe.total, 6);
        assert_eq!(probe.at.len(), KEPT);
    }

    #[test]
    fn a_signature_cut_by_the_end_or_overlapping_itself_is_handled() {
        let mut probe = Probe {
            at: vec![],
            total: 0,
        };
        search(&mut probe, 0, &[0, 7, 7, 7, 7, 7], &[7, 7]);
        assert_eq!(probe.total, 4, "overlapping places each count");
        let mut probe = Probe {
            at: vec![],
            total: 0,
        };
        search(&mut probe, 0, &[0, 0, 1, 2], &[1, 2, 3]);
        assert_eq!(probe.total, 0, "cut by the end");
        search(&mut probe, 0, &[1, 2], &[]);
        assert_eq!(probe.total, 0, "no signature, no places");
    }

    #[test]
    fn the_line_says_whether_the_table_agrees() {
        let probe = Probe {
            at: vec![0xe4e3d0],
            total: 1,
        };
        let line = describe(&probe, 32, Some(0xe4e3d0));
        assert!(
            line.contains("begin once (1 place: title+0xe4e3d0)"),
            "{line}"
        );
        assert!(line.contains("is among them"), "{line}");
        assert!(describe(&probe, 32, Some(0x1000)).contains("is NOT among them"));
        let none = Probe {
            at: vec![],
            total: 0,
        };
        assert!(describe(&none, 32, None).contains("begin none (0 places)"));
    }
}
