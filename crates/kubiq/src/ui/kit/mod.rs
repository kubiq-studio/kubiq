//! Reusable primitives, with no knowledge of the workbench.
//!
//! Only what `gpui-component` does not already give us belongs here — its `Icon`, `Kbd`, `Editor`,
//! `Textarea` and resizable group are used directly rather than wrapped.

use std::rc::Rc;

use gpui::{App, Window};

/// A handler the kit can call without knowing which view owns it. Call sites build one with
/// `ui::handler`.
pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// The same, for the callbacks that carry the row or tab that was clicked.
pub type IndexedAction = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Which [`KubiqIcon`] draws a harness — matched on the library's own id (`AgentTypeInfo::id`,
/// e.g. `"claude-code"`) where that reached the call site, or on the display name the host minted
/// for a live conversation (`AgentTypeInfo::label`) where only that did. Answers
/// [`KubiqIcon::HarnessAny`] for anything neither form names.
///
/// The fallback is deliberate, not an oversight: the asterisk this replaces is Claude's own mark,
/// so a harness with no mark drawn for it yet — or one this match cannot even identify — must
/// land on the honest "no harness named" icon rather than borrow Claude's, which is exactly the
/// bug this helper exists to close.
pub fn harness_icon(harness: &str) -> KubiqIcon {
    match harness {
        "claude-code" | "claude-code-acp" | "Claude Code" | "Claude Code (ACP)" => {
            KubiqIcon::HarnessClaudeCode
        }
        "codex" | "codex-acp" | "Codex" | "Codex (ACP)" => KubiqIcon::HarnessCodex,
        "opencode" => KubiqIcon::HarnessOpencode,
        "copilot" | "GitHub Copilot" => KubiqIcon::HarnessCopilotCli,
        "grok" | "Grok CLI" => KubiqIcon::HarnessGrok,
        _ => KubiqIcon::HarnessAny,
    }
}

pub mod blocks;
pub mod canvas;
pub mod colour;
pub mod controls;
pub mod files;
pub mod icons;
pub mod menu;
pub mod overlay;
pub mod panel;
pub mod popover;
pub mod quota;
mod ribbon;
pub mod scroll;
pub mod settings;
pub mod slider;
pub mod strip;
pub mod tree;

pub use colour::{HsvAction, colour_picker};
pub use controls::{
    ButtonStyle, RootStatus, RowAction, RowActionButton, badge, card, check_box, check_box_if,
    check_label, choice_pill, disclosure, elided, elided_middle, elided_with, field, ghost_button,
    ghost_button_if, hex_mark, icon_button, icon_button_if, icon_button_toned, key_tooltip, keycap,
    loading, meter, mono, pill, primary_button, primary_button_if, progress_ring, progress_ring_in,
    progress_ring_pair, pulse_animation, removable_tag, root_status, row_action, row_verb,
    secondary_button, section_label, section_loading, slab, spark, spark_fill, state_chip,
    status_dot, stepper, tag, text_button, text_button_if, toggle_pill, toggle_pill_if, type_tag,
};
pub use controls::{
    TEXT_FIELD_MAX, Width, choice_group, pill_row, text_area, text_field, text_field_with,
};
pub use files::{
    file_row, filter_bar, kind_icon, row_font, row_height, row_indent, twisty, view_switch,
};
pub use icons::KubiqIcon;

/// The Kubiq agent, on each surface that shows it (`D345`): the one-colour mark of Kubiq.
pub const KUBIQ_AGENT_ICON: KubiqIcon = KubiqIcon::TitlebarAbout;

pub use menu::{
    Checklist, ChecklistRow, ContextItem, MultiPicker, Picker, PickerStyle, context_menu, context_panel, multi_label,
    multi_order,
};
pub use overlay::{
    confirm_modal, modal, modal_locked, modal_note, modal_sized, modal_sized_pinned, prompt_modal,
    toast, toast_layer,
};
pub use panel::{Tab, panel, panel_header, tab_strip};
pub use popover::{popover, popover_at};
pub use quota::quota_ring;
pub use ribbon::{RIBBON_SIZE, Ribbon, RibbonCorner, ribbon};
pub use scroll::{EstimatedList, ScrollArea, list_gutter, list_scrollbar, scroll_area, scroll_area_with, scrollbar, settle};
pub use settings::{
    DialogSpec, ListHeader, NavGroup, NavItem, Notice, OnClick, RECORD_LIST_FILTER_ABOVE,
    SecretClear, SecretState, SecretVerbs, Status, banner, clear_detail_back, column,
    delete_control, detail_back, detail_banners, detail_footer, detail_page, detail_page_at, dialog,
    discard_confirm, draft_footer, form_group, form_page, heading, hint_row, inline_confirm,
    label_block, label_hint, list_header, list_row, list_row_marked, list_row_with, nav_item,
    plain_error, record_list, requires_record, resize_grip, row_delete_confirm, secret_row, section_bar,
    section_note, section_page, setting_row, setting_row_status, settings_search, settings_split,
    status_colour, status_line,
};
pub use slider::{Slider, slider_state};
pub use strip::{StripItem, StripRow, ToolStrip, split_chevron, split_pair};
pub use tree::{Disclosure, tree_body, tree_line};
