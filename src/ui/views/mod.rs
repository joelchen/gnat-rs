//! All views and modals for `gnat-rs`.

pub mod command_output;
pub mod confirm;
pub mod consumer_detail;
pub mod consumer_lag;
pub mod consumer_list;
pub mod create_forms;
pub mod dashboard;
pub mod debug;
pub mod finder;
pub mod kv_detail;
pub mod kv_list;
pub mod kv_watch;
pub mod message_browser;
pub mod message_monitor;
pub mod object_detail;
pub mod object_list;
pub mod playground;
pub mod profile_modal;
pub mod request_reply;
pub mod stream_detail;
pub mod stream_list;
pub mod subject_explorer;

pub use command_output::CommandOutputView;
pub use confirm::{ConfirmAction, ConfirmDeleteModal, ConfirmModal};
pub use consumer_detail::{ConsumerDetailEvent, ConsumerDetailView};
pub use consumer_lag::{ConsumerLagEntry, ConsumerLagEvent, ConsumerLagView};
pub use consumer_list::{ConsumerListEvent, ConsumerListView};
pub use create_forms::{
    FormField, FormFieldKind, FormKind, FormModal, build_consumer_config, build_kv_config,
    build_object_store_config, build_stream_config,
};
pub use dashboard::{DashboardEvent, DashboardView, RateHistory};
pub use debug::{DebugData, DebugScreenView, PONS, VERSION};
pub use finder::{FinderItem, FinderTarget, GlobalFinderModal};
pub use kv_detail::{KvDetailEvent, KvDetailView, KvHistoryModal, order_kv_keys};
pub use kv_list::{KvListEvent, KvListView};
pub use kv_watch::{KvWatchView, KvWatchViewEvent};
pub use message_browser::{
    BROWSER_PAGE_BYTES, BROWSER_PAGE_MSGS, MessageBrowserEvent, MessageBrowserView,
};
pub use message_monitor::{
    MAX_RETAINED_BYTES, MAX_RETAINED_MSGS, MessageMonitorEvent, MessageMonitorView, MonitorStatus,
    filter_messages,
};
pub use object_detail::{ObjectDetailEvent, ObjectDetailView};
pub use object_list::{ObjectListEvent, ObjectListView};
pub use playground::{PlaygroundEvent, PlaygroundView};
pub use profile_modal::{ProfileFormModal, ProfileModal, ProfileModalEvent};
pub use request_reply::{RequestEntry, RequestReplyEvent, RequestReplyView};
pub use stream_detail::{StreamDetailEvent, StreamDetailView, SubjectBreakdownModal};
pub use stream_list::{StreamListEvent, StreamListView};
pub use subject_explorer::{
    FlatTreeRow, SubjectExplorerEvent, SubjectExplorerView, SubjectInputInfo, SubjectTreeNode,
    build_subject_tree, strip_wildcard,
};
