use doc_plugin_api::PluginEvent;
use std::collections::VecDeque;

/// Lightweight FIFO event bus recording workspace lifecycle events for plugins and listeners.
#[derive(Debug, Default)]
pub struct EventBus {
    queue: VecDeque<PluginEvent>,
}

impl EventBus {
    pub fn emit(&mut self, event: PluginEvent) {
        self.queue.push_back(event);
    }

    pub fn drain(&mut self) -> Vec<PluginEvent> {
        self.queue.drain(..).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}
