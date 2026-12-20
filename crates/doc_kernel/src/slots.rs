use doc_plugin_api::{PluginSlotContribution, SlotLocation, UiNode};

#[derive(Debug, Clone, PartialEq)]
pub struct RegisteredSlot {
    pub plugin_id: String,
    pub slot_id: String,
    pub location: SlotLocation,
    pub title: String,
    pub rendered: Option<UiNode>,
}

/// Registry holding active plugin UI slot contributions and their latest declarative `UiNode`.
#[derive(Debug, Default, Clone)]
pub struct SlotRegistry {
    slots: Vec<RegisteredSlot>,
}

impl SlotRegistry {
    pub fn register(&mut self, plugin_id: &str, contrib: &PluginSlotContribution) {
        self.slots
            .retain(|s| !(s.plugin_id == plugin_id && s.slot_id == contrib.id));
        self.slots.push(RegisteredSlot {
            plugin_id: plugin_id.to_string(),
            slot_id: contrib.id.clone(),
            location: contrib.location,
            title: contrib.title.clone(),
            rendered: None,
        });
    }

    pub fn clear(&mut self) {
        self.slots.clear();
    }

    pub fn unregister_plugin(&mut self, plugin_id: &str) {
        self.slots.retain(|s| s.plugin_id != plugin_id);
    }

    pub fn set_rendered(&mut self, plugin_id: &str, slot_id: &str, node: Option<UiNode>) {
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|s| s.plugin_id == plugin_id && s.slot_id == slot_id)
        {
            slot.rendered = node;
        }
    }

    pub fn all(&self) -> &[RegisteredSlot] {
        &self.slots
    }

    pub fn by_location(&self, location: SlotLocation) -> Vec<&RegisteredSlot> {
        self.slots
            .iter()
            .filter(|s| s.location == location)
            .collect()
    }

    pub fn find(&self, plugin_id: &str, slot_id: &str) -> Option<&RegisteredSlot> {
        self.slots
            .iter()
            .find(|s| s.plugin_id == plugin_id && s.slot_id == slot_id)
    }
}
