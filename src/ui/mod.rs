//! Terminal UI controller, preview widgets, and view components.

pub mod app;
pub mod preview;
pub mod views;

pub use app::{
    ActiveModal, ActiveView, App, BUILTIN_COMMANDS, HelpModal, SubPromptKind, ThemeSelectorModal,
    Toast, ToastKind,
};
pub use preview::{
    DiffLine, DiffLineKind, MasterDetailLayout, ScrollTextView, ScrollableDiffViewer,
    escape_dynamic_text, handle_master_detail_preview, handle_text_view_scroll,
    unescape_dynamic_text,
};
