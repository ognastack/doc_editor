pub mod activity;
pub mod agent_access;
pub mod agent_config;
pub mod agent_fs;
pub mod api;
pub mod buffers;
pub mod chart;
pub mod clip;
pub mod commands;
pub mod drawing;
pub mod embed;
pub mod events;
pub mod files;
pub mod graph;
pub mod index;
pub mod link_moves;
pub mod notes;
pub mod paste;
pub mod provenance;
pub mod query;
pub mod runtime;
pub mod search;
pub mod slots;
pub mod theme_edit;
pub mod themes;
pub mod workspace;

pub use activity::{
    ActivityAction, ActivityEntry, ActivityFilter, ActivityLog, ActivityPage, ActivitySource,
    RefusalReason, RenameTracker, SourceFilter,
};
pub use agent_access::{
    AccessRefusal, AgentOp, FolderError, TopLinks, check_agent_access, folder_within,
    folders_after_removal, folders_after_rename, is_agent_instruction_file, normalize_folder,
    write_allowed,
};
pub use agent_config::{AgentConfigReview, AgentConfigTrust, Approved, ChangeKind, ConfigSummary};
pub use agent_fs::{AgentFsError, AgentRead, AgentWrite, TextStamp, simplify_verbatim};
pub use api::{
    ApiError, LinkIssue, LinkProblem, NoteCapture, NoteRename, NoteWrite, PlannedChange, text_hash,
};
pub use buffers::{AUTOSAVE_DEBOUNCE, BufferManager, DocumentBuffer};
pub use clip::{
    ClipFailure, DownloadedClip, SavedClip, SourceEntry, cite_link, clip_address,
    download_clipping, download_clipping_cancellable,
};
pub use commands::{CommandDescriptor, CommandOwner, CommandRegistry, core_commands};
pub use events::EventBus;
pub use files::{FileKind, FilePreview, TablePreview, TextPreview};
pub use graph::{GraphEdge, GraphEdgeKind, GraphFilter, GraphNode, GraphNodeKind, VaultGraph};
pub use index::{
    BacklinkEntry, LinkKind, NoteConnections, NoteProperties, OutgoingLink, RecentNote, VaultIndex,
    WebLinkRef,
};
pub use notes::{CaptureOutcome, CreatedFromTemplate};
pub use provenance::{NoteProvenance, WebOrigin, WebReason};
pub use query::TableRows;
pub use runtime::{NoopPluginRuntime, PluginRuntime};
pub use search::{
    FileSearchResult, QuickSwitchItem, SearchMatchLine, fuzzy_match_notes, fuzzy_score,
    rank_vault_roots, search_vault_fulltext, search_vault_fulltext_with,
};
pub use slots::{RegisteredSlot, SlotRegistry};
pub use workspace::{AutosaveOutcome, DiskSyncOutcome, WorkspaceKernel, is_visible_vault_file};
