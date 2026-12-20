use crate::workspace::WorkspaceKernel;
use doc_markdown::{BlockReplacement, FencedCodeBlock};
use doc_plugin_api::{PluginInfo, PluginResponse};
use std::sync::Arc;

/// Dependency-inversion boundary implemented by `doc_plugin_host::PluginManager` and
/// `doc_plugin_host::ThreadedPluginRuntime`.
///
/// Keeping this trait in `doc_kernel` lets both `doc_kernel` and `doc_ui` stay completely
/// free of `wasmi` or native plugin-loading dependencies while `doc_app` composes the layers.
pub trait PluginRuntime {
    fn list_plugins(&self) -> Vec<PluginInfo>;

    fn set_plugin_enabled(&mut self, plugin_id: &str, enabled: bool, kernel: &mut WorkspaceKernel);

    fn reload_plugins(&mut self, kernel: &mut WorkspaceKernel);

    fn execute_command(
        &mut self,
        command_id: &str,
        kernel: &mut WorkspaceKernel,
    ) -> Option<PluginResponse>;

    fn render_block(
        &mut self,
        block: &FencedCodeBlock,
        note_path: &str,
        kernel: &WorkspaceKernel,
    ) -> Option<BlockReplacement>;

    fn transform_markdown(
        &mut self,
        note_path: &str,
        content: &str,
        kernel: &WorkspaceKernel,
    ) -> String {
        let _ = (note_path, kernel);
        content.to_string()
    }

    fn refresh_slots(&mut self, kernel: &mut WorkspaceKernel);

    fn handle_ui_action(
        &mut self,
        plugin_id: &str,
        slot_id: &str,
        action_id: &str,
        payload: Option<String>,
        kernel: &mut WorkspaceKernel,
    ) -> Option<PluginResponse>;

    fn dispatch_events(&mut self, kernel: &mut WorkspaceKernel);

    /// Attach a wake callback (e.g., Rune's `Waker`) so background plugin workers can trigger
    /// a UI repaint as soon as off-thread slot updates complete.
    fn attach_wake(&mut self, _wake: Option<Arc<dyn Fn() + Send + Sync>>) {}

    /// Enqueue a debounced, non-blocking background refresh of plugin slots and queued events.
    ///
    /// Returns `true` when handled asynchronously on a worker thread, or `false` when the
    /// runtime is synchronous (callers fall back to `dispatch_events` + `refresh_slots`).
    fn schedule_background_sync(&mut self, _kernel: &mut WorkspaceKernel) -> bool {
        false
    }

    /// Apply any completed off-thread slot renders and plugin mutations to `kernel`.
    /// Returns `true` if UI-visible state changed.
    fn poll_async_updates(&mut self, _kernel: &mut WorkspaceKernel) -> bool {
        false
    }
}

/// Default no-op runtime used in tests or when no plugin host is attached.
#[derive(Debug, Default)]
pub struct NoopPluginRuntime;

impl PluginRuntime for NoopPluginRuntime {
    fn list_plugins(&self) -> Vec<PluginInfo> {
        Vec::new()
    }

    fn set_plugin_enabled(
        &mut self,
        _plugin_id: &str,
        _enabled: bool,
        _kernel: &mut WorkspaceKernel,
    ) {
    }

    fn reload_plugins(&mut self, _kernel: &mut WorkspaceKernel) {}

    fn execute_command(
        &mut self,
        _command_id: &str,
        _kernel: &mut WorkspaceKernel,
    ) -> Option<PluginResponse> {
        None
    }

    fn render_block(
        &mut self,
        _block: &FencedCodeBlock,
        _note_path: &str,
        _kernel: &WorkspaceKernel,
    ) -> Option<BlockReplacement> {
        None
    }

    fn refresh_slots(&mut self, _kernel: &mut WorkspaceKernel) {}

    fn handle_ui_action(
        &mut self,
        _plugin_id: &str,
        _slot_id: &str,
        _action_id: &str,
        _payload: Option<String>,
        _kernel: &mut WorkspaceKernel,
    ) -> Option<PluginResponse> {
        None
    }

    fn dispatch_events(&mut self, kernel: &mut WorkspaceKernel) {
        let _ = kernel.events.drain();
    }
}
