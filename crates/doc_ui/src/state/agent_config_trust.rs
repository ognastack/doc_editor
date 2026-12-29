//! The trust step before the Agent panel's agent starts with the vault's own agent config
//! (`.claude/settings.json`, `.mcp.json`, `.gemini/settings.json`, `CLAUDE.md`…): the agent
//! runs the commands those files name as the user, so config the user hasn't trusted (or that
//! changed since) is shown first, with three choices: trust it and start, start without it
//! (for agents that have a way), or cancel.
//!
//! The decision is the kernel's ([`doc_kernel::agent_config`]); this holds the prompt, which
//! start it belongs to, and what the agent was started with, to say when the config changed
//! while it ran.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use doc_agent::{AgentCommand, WithoutProjectSettings, acp, without_project_settings};
use doc_kernel::{AgentConfigReview, AgentConfigTrust, Approved, WorkspaceKernel};
use doc_storage::agent_config::AgentFamily;

use super::AppState;
use super::agent::PermissionDiffRows;

/// The panel's note when the agent starts without the vault's settings.
pub const STARTED_WITHOUT_SETTINGS: &str = "Started without the vault's own agent settings";
/// The prompt's note when the files changed between showing them and the click.
pub const CHANGED_WHILE_REVIEWING: &str = "The files changed while you were reviewing them";

/// What the agent is started with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigLaunch {
    pub env: Vec<(OsString, OsString)>,
    pub session_meta: Option<acp::Meta>,
    /// Started without the vault's settings.
    pub skipped: bool,
    /// The agents that honour that: any other is stopped before its session.
    pub require: Option<doc_agent::AgentRequirement>,
}

impl ConfigLaunch {
    fn skip(how: &WithoutProjectSettings) -> Self {
        Self {
            env: how.env.clone(),
            session_meta: how.session_meta.clone(),
            skipped: true,
            require: Some(how.requires),
        }
    }
}

/// The trust prompt, shown in place of the conversation.
pub struct ConfigTrustPrompt {
    pub review: AgentConfigReview,
    /// Never trusted for this agent (otherwise changed since it was).
    pub new: bool,
    /// Each change's lines, as the review lists them.
    pub diffs: Vec<Option<Arc<PermissionDiffRows>>>,
    /// How this agent starts without the files; `None` when it has no known way.
    pub skip: Option<WithoutProjectSettings>,
    /// Why the prompt is shown again ([`CHANGED_WHILE_REVIEWING`]).
    pub notice: Option<String>,
    /// Every row of every change is drawn (not only the first ones).
    pub show_all: bool,
}

/// What the agent was started with, to tell when the vault's config changed while it ran.
struct StartedWith {
    root: PathBuf,
    family: AgentFamily,
    fingerprint: Option<String>,
    files: BTreeMap<String, String>,
}

/// The panel's trust step.
#[derive(Default)]
pub struct ConfigTrustState {
    pub prompt: Option<ConfigTrustPrompt>,
    /// The user chose to start without this config (vault, agent, fingerprint): later starts
    /// do the same without asking while it stays as it is.
    skip_for: Option<(PathBuf, AgentFamily, String)>,
    started_with: Option<StartedWith>,
    /// What the last start was given, for tests.
    #[cfg(test)]
    pub last_launch: Option<ConfigLaunch>,
}

impl ConfigTrustState {
    /// The agent didn't start after all: there is no run to compare with.
    pub(crate) fn forget_start(&mut self) {
        self.started_with = None;
    }
}

/// The family of the agent `command` starts.
pub fn agent_family(command: &AgentCommand) -> AgentFamily {
    AgentFamily::from_program(&command.program)
}

/// The agent's name at the start of a sentence.
pub fn family_title(family: AgentFamily) -> &'static str {
    match family {
        AgentFamily::Other => "This agent",
        f => f.name(),
    }
}

fn diff_rows(review: &AgentConfigReview) -> Vec<Option<Arc<PermissionDiffRows>>> {
    review
        .changes
        .iter()
        .map(|c| {
            c.diff.as_ref().map(|d| {
                Arc::new(PermissionDiffRows {
                    items: doc_markdown::diff::display(d, doc_markdown::diff::CONTEXT),
                    diff: d.clone(),
                })
            })
        })
        .collect()
}

impl AppState {
    /// Keep approved agent config texts in the app's data folder, to show what changed (the
    /// app does this at start; tests and scenes keep none).
    pub fn use_agent_config_data_dir(&mut self) {
        self.kernel
            .set_agent_config_copies(doc_storage::agent_config::ApprovedCopies::new(
                doc_storage::agent_config::ApprovedCopies::default_dir(),
            ));
    }

    /// Where and what [`Self::agent_start`] would start, after its checks (a status says why
    /// not).
    pub(crate) fn agent_start_target(&mut self) -> Option<(PathBuf, AgentCommand)> {
        let Some(root) = self.kernel.agent_vault_root() else {
            self.set_status("Open a vault to use an agent");
            return None;
        };
        if !self.agent_enabled_for_vault() {
            self.set_status("Enable the agent for this vault first");
            return None;
        }
        let Some(command) = self.agent_command() else {
            self.set_status("Choose an agent first");
            return None;
        };
        Some((root, command))
    }

    /// Whether `command` may start with the vault's config as it is: with it when there is
    /// none or it is trusted, without it when the user chose that for this very config;
    /// otherwise the prompt opens and there is no start (`None`).
    pub(crate) fn agent_config_gate(&mut self, command: &AgentCommand) -> Option<ConfigLaunch> {
        let family = agent_family(command);
        let state = self.kernel.agent_config_trust(family);
        let Some(review) = state.review() else {
            return Some(ConfigLaunch::default());
        };
        let root = self.kernel.agent_vault_root()?;
        if let (Some((r, f, fp)), Some(how)) = (
            &self.agent.config_trust.skip_for,
            without_project_settings(command),
        ) && *r == root
            && *f == family
            && Some(fp.as_str()) == review.fingerprint()
        {
            self.agent
                .transcript
                .notice(STARTED_WITHOUT_SETTINGS, false);
            return Some(ConfigLaunch::skip(&how));
        }
        self.agent_show_config_trust_state(state, command, None);
        None
    }

    fn agent_show_config_trust_state(
        &mut self,
        state: AgentConfigTrust,
        command: &AgentCommand,
        notice: Option<String>,
    ) {
        let new = matches!(state, AgentConfigTrust::New(_));
        let (AgentConfigTrust::New(review) | AgentConfigTrust::Changed(review)) = state else {
            return;
        };
        self.agent.config_trust.prompt = Some(ConfigTrustPrompt {
            diffs: diff_rows(&review),
            review: *review,
            new,
            skip: without_project_settings(command),
            notice,
            show_all: false,
        });
        // The prompt takes the panel's place: the access settings close.
        self.agent.settings_open = false;
    }

    /// Show the trust prompt for `review` (as [`Self::agent_start`] does when it finds config
    /// the user hasn't trusted); for scenes, which have no agent to start.
    pub fn agent_show_config_trust(&mut self, review: AgentConfigReview, new: bool) {
        let command = self
            .agent_command()
            .unwrap_or_else(|| AgentCommand::new("", Vec::<String>::new()));
        let state = if new {
            AgentConfigTrust::New(Box::new(review))
        } else {
            AgentConfigTrust::Changed(Box::new(review))
        };
        self.agent_show_config_trust_state(state, &command, None);
    }

    /// "Trust and start": trust the config shown, if it is still what is in the vault, and
    /// start the agent with it. If it changed meanwhile, the prompt shows it as it is now.
    pub fn agent_trust_config_and_start(&mut self) {
        let Some(prompt) = self.agent.config_trust.prompt.take() else {
            return;
        };
        let Some((root, command)) = self.agent_start_target() else {
            return;
        };
        // What the editor still has to save is what the agent will read: saved first, so a
        // change typed into an instruction file since is caught below.
        self.flush_all_dirty_keeping_windows();
        let family = prompt.review.family;
        let shown = prompt.review.fingerprint().unwrap_or_default().to_owned();
        match self.kernel.approve_agent_config(family, &shown) {
            Ok(how) => {
                match how {
                    Approved::Remembered => {
                        self.persist_config();
                        self.set_status(format!(
                            "Trusted this vault's settings for {}",
                            family.name()
                        ));
                    }
                    Approved::ThisTimeOnly => self.set_status(
                        "Started with this vault's settings this once: they can't be pinned",
                    ),
                }
                self.agent_spawn(root, command, ConfigLaunch::default());
            }
            // Gone meanwhile: nothing of the vault's is loaded.
            Err(AgentConfigTrust::NoConfig | AgentConfigTrust::Trusted { .. }) => {
                self.agent_spawn(root, command, ConfigLaunch::default());
            }
            Err(now) => {
                self.agent_show_config_trust_state(
                    now,
                    &command,
                    Some(CHANGED_WHILE_REVIEWING.to_owned()),
                );
            }
        }
    }

    /// "Start without project settings": start the agent the way it skips its folder's
    /// settings, and do the same at later starts while the config stays as shown.
    pub fn agent_start_without_project_settings(&mut self) {
        let Some(prompt) = self.agent.config_trust.prompt.take() else {
            return;
        };
        let Some((root, command)) = self.agent_start_target() else {
            return;
        };
        let Some(how) = without_project_settings(&command) else {
            self.agent.config_trust.prompt = Some(prompt);
            return;
        };
        self.flush_all_dirty_keeping_windows();
        if let Some(fp) = prompt.review.fingerprint() {
            self.agent.config_trust.skip_for =
                Some((root.clone(), prompt.review.family, fp.into()));
        }
        self.agent
            .transcript
            .notice(STARTED_WITHOUT_SETTINGS, false);
        self.agent_spawn(root, command, ConfigLaunch::skip(&how));
    }

    /// "Cancel": close the prompt; the agent doesn't start.
    pub fn agent_cancel_config_trust(&mut self) {
        self.agent.config_trust.prompt = None;
    }

    /// Draw every row of the prompt's changes, or only the first ones again.
    pub fn agent_config_toggle_show_all(&mut self) {
        if let Some(p) = &mut self.agent.config_trust.prompt {
            p.show_all = !p.show_all;
        }
    }

    /// Whether the user trusted this vault's settings for the selected agent.
    pub fn agent_config_trusted_for_selected(&self) -> bool {
        self.agent_command()
            .is_some_and(|c| self.kernel.agent_config_approved(agent_family(&c)))
    }

    /// Forget which of this vault's agent settings the user trusted: every agent asks again.
    pub fn agent_forget_config_trust(&mut self) {
        self.kernel.forget_agent_config_trust();
        self.agent.config_trust.skip_for = None;
        self.persist_config();
        self.set_status("This vault's agent settings will be shown again before the next start");
    }

    /// Note what the agent starts with, to tell later whether the config changed while it ran.
    pub(crate) fn agent_config_note_start(
        &mut self,
        root: &std::path::Path,
        command: &AgentCommand,
        launch: &ConfigLaunch,
    ) {
        let family = agent_family(command);
        let (fingerprint, files) = WorkspaceKernel::agent_config_files_at(root, family);
        self.agent.config_trust.started_with = Some(StartedWith {
            root: root.to_path_buf(),
            family,
            fingerprint,
            files,
        });
        #[cfg(test)]
        {
            self.agent.config_trust.last_launch = Some(launch.clone());
        }
        #[cfg(not(test))]
        let _ = launch;
    }

    /// The agent stopped: if the vault's config for it changed while it ran (the agent may
    /// have written it), say so; the next start asks.
    pub(crate) fn agent_config_check_after_run(&mut self) {
        let Some(started) = self.agent.config_trust.started_with.take() else {
            return;
        };
        let (fingerprint, files) =
            WorkspaceKernel::agent_config_files_at(&started.root, started.family);
        if fingerprint == started.fingerprint {
            return;
        }
        let changed = files
            .iter()
            .find(|(rel, hash)| started.files.get(*rel) != Some(*hash))
            .map(|(rel, _)| rel.clone())
            .or_else(|| {
                started
                    .files
                    .keys()
                    .find(|rel| !files.contains_key(*rel))
                    .cloned()
            })
            .unwrap_or_default();
        let text = if fingerprint.is_some() {
            format!(
                "This vault's agent settings changed while the agent ran ({changed}); you'll be \
                 asked to review them before the next start."
            )
        } else {
            format!("This vault's agent settings were removed while the agent ran ({changed}).")
        };
        self.agent.transcript.notice(text, false);
    }
}
