// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/sys.rs
#![allow(unsafe_code)]
//! The part of libghostty-vt's C interface Gimbal Terminal uses, written from the
//! 1.0.2 headers. The library promises that a program built against any 1.x
//! keeps working with every later 1.x, so these stay valid without rebuilding
//! them for each release.
//!
//! Each item names its header and line at 1.0.2. Nothing here is public:
//! [`crate::vt`], [`crate::select`], [`crate::keys`] and [`crate::mouse`] are the
//! safe way in.

use std::ffi::{c_char, c_void};

/// Every library object is an opaque pointer.
pub type Handle = *mut c_void;

/// `GhosttyString`, types.h:439
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Str {
    pub ptr: *const u8,
    pub len: usize,
}

/// `GhosttyBuffer`, types.h:455
#[repr(C)]
pub struct Buffer {
    pub ptr: *mut u8,
    pub cap: usize,
    pub len: usize,
}

/// `GhosttyColorRgb`, color.h:48
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// `GhosttyTerminalWriteStop`, terminal.h:429. `size` must be set.
#[repr(C)]
#[derive(Default)]
pub struct WriteStop {
    pub size: usize,
    pub consumed: usize,
    pub reached: u32,
    pub kind: i32,
    pub introducer: i32,
    pub end: i32,
    pub byte: u8,
}

/// `GhosttyTerminalUnknownOscSequence`, terminal.h
#[repr(C)]
#[derive(Clone, Copy)]
pub struct UnknownOsc {
    pub truncated: bool,
    pub content: Str,
    pub terminator: i32,
}

#[repr(C)]
pub union UnknownValue {
    pub osc: UnknownOsc,
    _padding: [u64; 16],
}

/// `GhosttyTerminalUnknownSequence`, terminal.h
#[repr(C)]
pub struct Unknown {
    pub tag: i32,
    pub value: UnknownValue,
}

/// `GhosttyTerminalDesktopNotification`, terminal.h:1157: 32 bytes, a frozen
/// layout.
#[repr(C)]
pub struct Notification {
    pub title: Str,
    pub body: Str,
}

/// `GhosttyTerminalModeConfig`, terminal.h
#[repr(C)]
#[derive(Default)]
pub struct Mode {
    pub mode: u16,
    pub value: bool,
}

/// `GhosttyTerminalMemoryUsage`, terminal.h:470. `size` must be set.
#[repr(C)]
#[derive(Default)]
pub struct Memory {
    pub size: usize,
    pub compression_supported: bool,
    pub primary_pages: u64,
    pub primary_virtual: u64,
    pub primary_resident: u64,
    pub rest: [u64; 9],
}

/// `GhosttyPointCoordinate`, point.h
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Coordinate {
    pub x: u16,
    pub y: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union PointValue {
    pub coordinate: Coordinate,
    _padding: [u64; 2],
}

/// `GhosttyPoint`, point.h
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Point {
    pub tag: i32,
    pub value: PointValue,
}

/// `GhosttyGridRef`, grid_ref.h:100
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GridRef {
    pub node: *mut c_void,
    pub x: u16,
    pub y: u16,
}

/// `GhosttySelection`, selection.h:130: 40 bytes, a frozen layout.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Selection {
    pub start: GridRef,
    pub end: GridRef,
    pub rectangle: bool,
}

/// `GhosttySelectionBuffer`, selection.h:142
#[repr(C)]
pub struct Selections {
    pub ptr: *mut Selection,
    pub cap: usize,
    pub len: usize,
}

/// `GhosttyTerminalSelectWordOptions`, selection.h:179. `size` must be set.
#[repr(C)]
pub struct SelectWord {
    pub size: usize,
    pub at: GridRef,
    pub boundaries: *const u32,
    pub boundaries_len: usize,
}

/// `GhosttyTerminalSelectLineOptions`, selection.h:237. `size` must be set.
#[repr(C)]
pub struct SelectLine {
    pub size: usize,
    pub at: GridRef,
    pub whitespace: *const u32,
    pub whitespace_len: usize,
    pub prompt_boundary: bool,
}

/// `GhosttyRenderStateRowSelection`, render.h:527. `size` must be set. Both
/// columns are in it.
#[repr(C)]
#[derive(Default)]
pub struct RowSelection {
    pub size: usize,
    pub start: u16,
    pub end: u16,
}

/// `GhosttyMouseEncoderSize`, mouse/encoder.h:103. `size` must be set.
#[repr(C)]
#[derive(Default)]
pub struct MouseSize {
    pub size: usize,
    pub width: u32,
    pub height: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding: [u32; 4],
}

/// `GhosttyMousePosition`, mouse/event.h:71
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MousePosition {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union ScrollValue {
    pub delta: isize,
    pub row: usize,
    _padding: [u64; 2],
}

/// `GhosttyTerminalScrollViewport`, terminal.h:165
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Scroll {
    pub tag: i32,
    pub value: ScrollValue,
}

/// `GhosttyStyleColor`, style.h: a one-byte tag and three bytes of value.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StyleColor {
    pub tag: u8,
    pub value: [u8; 3],
}

/// `GhosttyStyle`, style.h: 16 bytes, a frozen layout.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: StyleColor,
    pub bg: StyleColor,
    pub underline: StyleColor,
    pub flags: u16,
    pub reserved: u16,
}

/// `GhosttyRenderStateCursor`, render.h. `size` must be set.
#[repr(C)]
#[derive(Default)]
pub struct RenderCursor {
    pub size: usize,
    pub in_viewport: bool,
    pub x: u16,
    pub y: u16,
    pub wide_tail: bool,
    pub visible: bool,
    pub blinking: bool,
    pub password_input: bool,
    pub style: i32,
}

/// `GhosttyRenderStateColors`, render.h. `size` must be set.
#[repr(C)]
pub struct RenderColors {
    pub size: usize,
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    pub cursor_has_value: bool,
    pub palette: [Rgb; 256],
}

/// `GhosttyRenderStateOverscan`, render.h
#[repr(C)]
pub struct Overscan {
    pub above: u16,
    pub below: u16,
}

/// `GhosttyRenderStateRowId`, render.h: compare both words, nothing else.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RowId {
    pub bits: [u64; 2],
}

/// `GhosttyCellsView`, screen.h: borrowed until the next update.
#[repr(C)]
pub struct CellsView {
    pub ptr: *const u64,
    pub len: usize,
}

// The library checks a sized struct's `size`; these catch a slip here first.
// The ones without a size have a layout their header calls frozen.
const _: () = assert!(size_of::<Style>() == 16);
const _: () = assert!(size_of::<Point>() == 24);
const _: () = assert!(size_of::<GridRef>() == 16);
const _: () = assert!(size_of::<Selection>() == 40);
const _: () = assert!(size_of::<Unknown>() == 136);
const _: () = assert!(size_of::<Notification>() == 32);

unsafe extern "C" {
    /// build_info.h:264
    pub fn ghostty_version() -> *const c_char;
    /// allocator.h:259
    pub fn ghostty_free(allocator: *const c_void, ptr: *mut u8, len: usize);

    /// terminal.h:3114
    pub fn ghostty_terminal_new(
        allocator: *const c_void,
        out: *mut Handle,
        cols: u16,
        rows: u16,
    ) -> i32;
    /// terminal.h:3129
    pub fn ghostty_terminal_free(terminal: Handle);
    /// terminal.h:3172
    pub fn ghostty_terminal_resize(
        terminal: Handle,
        cols: u16,
        rows: u16,
        cell_width: u32,
        cell_height: u32,
    ) -> i32;
    /// terminal.h:3228
    pub fn ghostty_terminal_set(terminal: Handle, option: i32, value: *const c_void) -> i32;
    /// terminal.h:3259
    pub fn ghostty_terminal_vt_write(terminal: Handle, data: *const u8, len: usize);
    /// terminal.h:3307
    pub fn ghostty_terminal_vt_write_until(
        terminal: Handle,
        data: *const u8,
        len: usize,
        boundaries: u32,
        out: *mut WriteStop,
    ) -> i32;
    /// terminal.h:3447
    pub fn ghostty_terminal_scroll_viewport(terminal: Handle, behavior: Scroll) -> i32;
    /// terminal.h:3506
    pub fn ghostty_terminal_compress(terminal: Handle, mode: i32, out: *mut i32) -> i32;
    /// terminal.h:3535
    pub fn ghostty_terminal_get(terminal: Handle, data: i32, out: *mut c_void) -> i32;
    /// terminal.h:3608
    pub fn ghostty_terminal_grid_ref(terminal: Handle, point: Point, out: *mut GridRef) -> i32;
    /// terminal.h:3639
    pub fn ghostty_terminal_grid_ref_track(terminal: Handle, point: Point, out: *mut Handle)
    -> i32;
    /// terminal.h:3672
    pub fn ghostty_terminal_point_from_grid_ref(
        terminal: Handle,
        at: *const GridRef,
        tag: i32,
        out: *mut Coordinate,
    ) -> i32;
    /// grid_ref_tracked.h:37
    pub fn ghostty_tracked_grid_ref_free(tracked: Handle);
    /// grid_ref_tracked.h:79
    pub fn ghostty_tracked_grid_ref_point(tracked: Handle, tag: i32, out: *mut Coordinate) -> i32;
    /// selection.h:792
    pub fn ghostty_terminal_select_word(
        terminal: Handle,
        options: *const SelectWord,
        out: *mut Selection,
    ) -> i32;
    /// selection.h:849
    pub fn ghostty_terminal_select_line(
        terminal: Handle,
        options: *const SelectLine,
        out: *mut Selection,
    ) -> i32;
    /// grid_ref.h:122
    pub fn ghostty_grid_ref_cell(at: *const GridRef, out: *mut u64) -> i32;

    /// grid_ref.h:184
    pub fn ghostty_grid_ref_graphemes(
        at: *const GridRef,
        out: *mut u32,
        len: usize,
        written: *mut usize,
    ) -> i32;
    /// grid_ref.h:226
    pub fn ghostty_grid_ref_hyperlink_uri(
        at: *const GridRef,
        out: *mut u8,
        len: usize,
        written: *mut usize,
    ) -> i32;

    /// search.h:239
    pub fn ghostty_search_new(allocator: *const c_void, out: *mut Handle, terminal: Handle) -> i32;
    /// search.h:257
    pub fn ghostty_search_free(search: Handle);
    /// search.h:276
    pub fn ghostty_search_tick(search: Handle, status: *mut i32) -> i32;
    /// search.h:301
    pub fn ghostty_search_feed(search: Handle) -> i32;
    /// search.h:400
    pub fn ghostty_search_set(search: Handle, option: i32, value: *const c_void) -> i32;
    /// search.h:427
    pub fn ghostty_search_get(search: Handle, data: i32, out: *mut c_void) -> i32;

    /// screen.h:351
    pub fn ghostty_cell_get(cell: u64, data: i32, out: *mut c_void) -> i32;
    /// screen.h:384
    pub fn ghostty_cell_get_multi(
        cell: u64,
        count: usize,
        keys: *const i32,
        values: *mut *mut c_void,
        written: *mut usize,
    ) -> i32;

    /// formatter.h:234
    pub fn ghostty_formatter_terminal_new(
        allocator: *const c_void,
        out: *mut Handle,
        terminal: Handle,
    ) -> i32;
    /// formatter.h:272
    pub fn ghostty_formatter_set(formatter: Handle, option: i32, value: *const c_void) -> i32;
    /// formatter.h:388
    pub fn ghostty_formatter_format_alloc(
        formatter: Handle,
        allocator: *const c_void,
        out: *mut *mut u8,
        len: *mut usize,
    ) -> i32;
    /// formatter.h:403
    pub fn ghostty_formatter_free(formatter: Handle);

    /// paste.h:223
    pub fn ghostty_paste_encode(
        data: *mut c_char,
        len: usize,
        bracketed: bool,
        out: *mut u8,
        cap: usize,
        written: *mut usize,
    ) -> i32;

    /// key/encoder.h:146
    pub fn ghostty_key_encoder_new(allocator: *const c_void, out: *mut Handle) -> i32;
    /// key/encoder.h:158
    pub fn ghostty_key_encoder_free(encoder: Handle);
    /// key/encoder.h:219
    pub fn ghostty_key_encoder_set_from_terminal(encoder: Handle, terminal: Handle) -> i32;
    /// key/encoder.h:295
    pub fn ghostty_key_encoder_encode(
        encoder: Handle,
        event: Handle,
        out: *mut u8,
        cap: usize,
        written: *mut usize,
    ) -> i32;
    /// key/event.h:324
    pub fn ghostty_key_event_new(allocator: *const c_void, out: *mut Handle) -> i32;
    /// key/event.h:336
    pub fn ghostty_key_event_free(event: Handle);
    /// key/event.h:349
    pub fn ghostty_key_event_set_action(event: Handle, action: i32) -> i32;
    /// key/event.h:372
    pub fn ghostty_key_event_set_key(event: Handle, key: i32) -> i32;
    /// key/event.h:395
    pub fn ghostty_key_event_set_mods(event: Handle, mods: u16) -> i32;
    /// key/event.h:417
    pub fn ghostty_key_event_set_consumed_mods(event: Handle, mods: u16) -> i32;
    /// key/event.h:440
    pub fn ghostty_key_event_set_composing(event: Handle, composing: bool) -> i32;
    /// key/event.h:490
    pub fn ghostty_key_event_set_utf8(event: Handle, text: Str) -> i32;
    /// key/event.h:525
    pub fn ghostty_key_event_set_unshifted_codepoint(event: Handle, codepoint: u32) -> i32;

    /// mouse/encoder.h:187
    pub fn ghostty_mouse_encoder_new(allocator: *const c_void, out: *mut Handle) -> i32;
    /// mouse/encoder.h:197
    pub fn ghostty_mouse_encoder_free(encoder: Handle);
    /// mouse/encoder.h:225
    pub fn ghostty_mouse_encoder_set(encoder: Handle, option: i32, value: *const c_void) -> i32;
    /// mouse/encoder.h:248
    pub fn ghostty_mouse_encoder_set_from_terminal(encoder: Handle, terminal: Handle) -> i32;
    /// mouse/encoder.h:301
    pub fn ghostty_mouse_encoder_encode(
        encoder: Handle,
        event: Handle,
        out: *mut u8,
        cap: usize,
        written: *mut usize,
    ) -> i32;
    /// mouse/event.h:83
    pub fn ghostty_mouse_event_new(allocator: *const c_void, out: *mut Handle) -> i32;
    /// mouse/event.h:93
    pub fn ghostty_mouse_event_free(event: Handle);
    /// mouse/event.h:106
    pub fn ghostty_mouse_event_set_action(event: Handle, action: i32) -> i32;
    /// mouse/event.h:134
    pub fn ghostty_mouse_event_set_button(event: Handle, button: i32) -> i32;
    /// mouse/event.h:148
    pub fn ghostty_mouse_event_clear_button(event: Handle) -> i32;
    /// mouse/event.h:194
    pub fn ghostty_mouse_event_set_mods(event: Handle, mods: u16) -> i32;
    /// mouse/event.h:217
    pub fn ghostty_mouse_event_set_position(event: Handle, position: MousePosition) -> i32;

    /// render.h:623
    pub fn ghostty_render_state_new(allocator: *const c_void, out: *mut Handle) -> i32;
    /// render.h:636
    pub fn ghostty_render_state_free(state: Handle);
    /// render.h:664
    pub fn ghostty_render_state_update(state: Handle, terminal: Handle) -> i32;
    /// render.h:730
    pub fn ghostty_render_state_clean(state: Handle) -> i32;
    /// render.h:755
    pub fn ghostty_render_state_get(state: Handle, data: i32, out: *mut c_void) -> i32;
    /// render.h:825
    pub fn ghostty_render_state_set(state: Handle, option: i32, value: *const c_void) -> i32;
    /// render.h:849
    pub fn ghostty_render_state_row_iterator_new(allocator: *const c_void, out: *mut Handle)
    -> i32;
    /// render.h:860
    pub fn ghostty_render_state_row_iterator_free(iterator: Handle);
    /// render.h:878
    pub fn ghostty_render_state_row_iterator_next(iterator: Handle) -> bool;
    /// render.h:926
    pub fn ghostty_render_state_row_get(iterator: Handle, data: i32, out: *mut c_void) -> i32;
    /// render.h:1113
    pub fn ghostty_render_state_row_cells_new(allocator: *const c_void, out: *mut Handle) -> i32;
    /// render.h:1145
    pub fn ghostty_render_state_row_cells_select(cells: Handle, x: u16) -> i32;
    /// render.h:1167
    pub fn ghostty_render_state_row_cells_get(cells: Handle, data: i32, out: *mut c_void) -> i32;
    /// render.h:1215
    pub fn ghostty_render_state_row_cells_free(cells: Handle);
}

/// `GhosttyResult`, types.h:143
pub const SUCCESS: i32 = 0;
pub const OUT_OF_SPACE: i32 = -3;

/// `GhosttyTerminalOption`, terminal.h:2028
pub mod option {
    pub const USERDATA: i32 = 1;
    pub const WRITE_PTY: i32 = 2;
    pub const BELL: i32 = 3;
    pub const XTVERSION: i32 = 5;
    pub const COLOR_FOREGROUND: i32 = 12;
    pub const COLOR_BACKGROUND: i32 = 13;
    pub const COLOR_CURSOR: i32 = 14;
    pub const COLOR_PALETTE: i32 = 15;
    pub const KITTY_IMAGE_STORAGE_LIMIT: i32 = 16;
    pub const SELECTION: i32 = 22;
    pub const SCROLLBACK_MAX_BYTES: i32 = 28;
    pub const SCROLLBACK_MAX_LINES: i32 = 29;
    pub const DESKTOP_NOTIFICATION: i32 = 30;
    pub const MODE_DEFAULT: i32 = 34;
    pub const UNKNOWN_SEQUENCE: i32 = 36;
    pub const UNKNOWN_MAX_BYTES: i32 = 37;
    pub const RENDER_HOLD: i32 = 42;
}

/// `GhosttyTerminalData`, terminal.h:2665
pub mod data {
    pub const CURSOR_Y: i32 = 4;
    pub const ACTIVE_SCREEN: i32 = 6;
    pub const MOUSE_TRACKING: i32 = 11;
    pub const TOTAL_ROWS: i32 = 14;
    pub const SELECTION: i32 = 31;
    pub const VIEWPORT_ACTIVE: i32 = 32;
    pub const MODE: i32 = 37;
    pub const VT_GROUND: i32 = 38;
    pub const MEMORY_USAGE: i32 = 42;
}

/// `GhosttyTerminalBoundary`, terminal.h:204
pub mod boundary {
    pub const GROUND: u32 = 1 << 0;
    pub const OSC_END: u32 = 1 << 6;
}

/// `GhosttyFormatterOption`, formatter.h:141
pub mod format {
    pub const EMIT: i32 = 1;
    pub const UNWRAP: i32 = 2;
    pub const SELECTION: i32 = 4;
    pub const EXTRAS: i32 = 5;
}

/// `GhosttySearchStatus`, `…Data` and `…Option`, search.h
pub mod search {
    pub const FEED_REQUIRED: i32 = 1;
    pub const COMPLETE: i32 = 2;
    pub const STATUS: i32 = 1;
    pub const TOTAL_MATCHES: i32 = 3;
    pub const MATCHES: i32 = 6;
    pub const NEEDLE: i32 = 1;
}

/// `GhosttyMouseEncoderOption`, mouse/encoder.h:175
pub mod mouse {
    pub const SIZE: i32 = 3;
    pub const ANY_BUTTON_PRESSED: i32 = 4;
    pub const TRACK_LAST_CELL: i32 = 5;
}

/// `GhosttyCellData`, screen.h:159
pub mod cell {
    pub const CODEPOINT: i32 = 1;
    pub const CONTENT_TAG: i32 = 2;
    pub const WIDE: i32 = 3;
    pub const HAS_TEXT: i32 = 4;
    pub const STYLE_ID: i32 = 6;
    pub const COLOR_PALETTE: i32 = 10;
    pub const COLOR_RGB: i32 = 11;
}

/// `GhosttyRenderStateData`, `…Option`, `…RowData` and `…RowCellsData`, render.h
pub mod render {
    pub const DIRTY: i32 = 3;
    pub const ROW_ITERATOR: i32 = 4;
    pub const CURSOR: i32 = 18;
    pub const COLORS: i32 = 19;
    pub const OPT_OVERSCAN: i32 = 2;
    pub const ROW_DIRTY: i32 = 1;
    pub const ROW_CELLS: i32 = 3;
    pub const ROW_SELECTION: i32 = 4;
    pub const ROW_CELLS_RAW: i32 = 5;
    pub const ROW_VIEWPORT_Y: i32 = 6;
    pub const ROW_ID: i32 = 7;
    pub const CELL_STYLE: i32 = 2;
    pub const CELL_TEXT: i32 = 9;
}
