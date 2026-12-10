//! Where the title keeps what the mouse needs in its menus (`MIRANDA_UI_MOUSE=1`), and the
//! signature of its look function (`MIRANDA_MOUSE_LOOK_LOG=1`). Offsets of one known
//! build, from another review of its code: found by reading the game; unverified in
//! this tree until a run says so. The first bytes of each function were compared with
//! the executable of this build, read from the file (not run): they match.

use crate::TitleFunction;

/// What the menu mouse reads and calls in one build.
#[derive(Debug, Clone, Copy)]
pub struct UiMouseOffsets {
    /// A byte, non-zero while one of the title's front-end screens is up (guess: the
    /// pause menu, the map, shops; unverified).
    pub frontend_active: u32,
    /// An 8-byte pointer to the manager of the title's modal dialogs; the u32 at +0x14 of
    /// what it points to is non-zero while one is up (unverified).
    pub modal_manager: u32,
    /// The loop over the UI's active screens, `(count, screens)`: where the hover is
    /// handed to the title. At least five bytes of whole instructions in `expect`.
    pub screens_loop: TitleFunction,
    /// `(widget, out: *mut [f32; 4])`: the widget's rectangle `[x, y, w, h]`.
    pub get_bounds: TitleFunction,
    /// `(widget) -> u8`: true for a widget whose focus node holds a list (the title calls it
    /// with the widget of a focus node, not the node).
    pub controller_focusable: TitleFunction,
    /// The same for a focus manager's nodes.
    pub manager_focusable: TitleFunction,
    /// `(widget) -> u8`: the test the title uses for a node that has nothing below it.
    pub leaf_focusable: TitleFunction,
    /// `(widget) -> u64`: non-zero for a dynamic list.
    pub dyn_list: TitleFunction,
    /// `(list widget, index) -> i32`: the id of an item, -1 for none.
    pub list_item_id: TitleFunction,
    /// `(controller, mode, flag)`: moves the focus to the item written in the controller.
    pub controller_process_focus: TitleFunction,
    /// `(controller, *const target, mode)`: moves the focus to a widget.
    pub controller_set_target: TitleFunction,
    /// The same two for a focus manager.
    pub manager_process_focus: TitleFunction,
    pub manager_set_target: TitleFunction,
    /// The loop over the screens that are made inactive, `(count, screens)`: counted only.
    pub screens_deactivate: TitleFunction,
    /// The focus controller's "apply the focus" function, `(controller, flag, flag)`: the
    /// hover also runs in front of it, and its calls are counted.
    pub controller_process: TitleFunction,
    /// The focus controller's event handler `(controller, event)`: the same.
    pub controller_event: TitleFunction,
    /// The map's input handler's update, `(handler)`, called each frame while the map is open.
    pub map_update: TitleFunction,
    /// The map input handler's vtable (an offset of the image, which holds its address).
    pub map_vtable: u32,
    /// The focus controller's vtable (an offset of the image): slot 7 is a bare `ret` in the
    /// base interface, slot 8 the event handler (`controller_event`).
    pub controller_vtable: u32,
    /// The focus manager's vtable: slot 7 a bare `ret`, slot 8 the event handler at
    /// `manager_event`.
    pub manager_vtable: u32,
    pub manager_event: u32,
    /// The bare `ret` that slot 7 of both vtables holds.
    pub nop_stub: u32,
    /// An 8-byte pointer to the HUD manager: a sorted table of components, each shown or not.
    pub hud_manager: u32,
    /// The function a HUD component of the usual state class has in its vtable's slot 5.
    pub hud_state_function: u32,
}

/// The title's look function: where the camera's input is pulled each frame. The first
/// `LOOK_SIGNATURE.len()` bytes of it, which locate it in any build that has the same code
/// (the probe `MIRANDA_MOUSE_LOOK_LOG=1`; nothing is hooked). Eight bytes were not enough:
/// they begin 7,538 places in the code of the build below, thirty-two begin one.
pub const LOOK_SIGNATURE: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x58, 0xc5, 0x78, 0x29, 0x44,
    0x24, 0x40, 0xc5, 0xf8, 0x29, 0x7c, 0x24, 0x30, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x20, 0x89, 0xd3,
];

/// Where the build of `KNOWN_BUILDS` has it (from the image's base).
pub const LOOK_RVA: u32 = 0x00e4_e3d0;

const fn function(rva: u32, expect: &'static [u8]) -> TitleFunction {
    TitleFunction { rva, expect }
}

/// The offsets of the build `KNOWN_BUILDS` lists.
pub const UI_MOUSE: UiMouseOffsets = UiMouseOffsets {
    frontend_active: 0x0984_8c01,
    modal_manager: 0x09e2_4df8,
    // Pushes rsi, rdi, rbx; sub rsp, 0x20.
    screens_loop: function(0x022b_f310, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20]),
    get_bounds: function(
        0x0108_abf0,
        &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40, 0x48],
    ),
    controller_focusable: function(
        0x0232_f250,
        &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8d],
    ),
    manager_focusable: function(
        0x02a2_95f0,
        &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8d],
    ),
    // Pushes rsi, rdi, rbx; sub rsp, 0x30.
    leaf_focusable: function(0x00c8_0b90, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30]),
    dyn_list: function(
        0x008e_84e0,
        &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8d],
    ),
    list_item_id: function(
        0x02a2_bc50,
        &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x89, 0xd6],
    ),
    controller_process_focus: function(
        0x0232_e580,
        &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57],
    ),
    controller_set_target: function(
        0x0232_f300,
        &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
    ),
    manager_process_focus: function(
        0x02a2_8670,
        &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53],
    ),
    manager_set_target: function(
        0x02a2_8820,
        &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57],
    ),
    // Pushes rsi; sub rsp, 0x20; mov rsi, rcx.
    screens_deactivate: function(
        0x022b_f3a0,
        &[0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce],
    ),
    // Pushes r14, rsi, rdi, rbp, rbx.
    controller_process: function(0x0232_e970, &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53]),
    // Pushes r15, r14, r13, r12.
    controller_event: function(
        0x0186_01e0,
        &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
    ),
    map_update: function(
        0x0232_2ea0,
        &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
    ),
    map_vtable: 0x061b_ae50,
    controller_vtable: 0x061b_9f10,
    manager_vtable: 0x0631_4eb0,
    manager_event: 0x02a2_70a0,
    nop_stub: 0x0000_4380,
    hud_manager: 0x0999_abd8,
    hud_state_function: 0x04df_8430,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hooked_function_has_whole_instructions_to_displace() {
        // A detour displaces five to nineteen bytes.
        assert!((5..=19).contains(&UI_MOUSE.screens_loop.expect.len()));
    }

    #[test]
    fn the_look_signature_is_long_enough_to_be_alone() {
        assert_eq!(LOOK_SIGNATURE.len(), 32);
        // Its first eight bytes are the pushes that open many functions.
        assert_eq!(
            LOOK_SIGNATURE[..8],
            [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53]
        );
    }
}
