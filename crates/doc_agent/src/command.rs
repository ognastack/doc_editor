//! Agent launch commands, built-in presets, and program lookup.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// A program plus arguments that starts an ACP agent speaking JSON-RPC on stdio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl AgentCommand {
    pub fn new(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    /// Human-readable command line, e.g. `gemini --acp` (for display only; never re-parsed).
    /// The user may paste it into a shell (a sign-in command), so an argument with characters a
    /// shell treats specially is quoted: in double quotes when that is enough, otherwise in
    /// single quotes, where nothing is expanded.
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .map(shell_quote)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn shell_quote(part: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_./=:,+@%^".contains(c);
    if !part.is_empty() && part.chars().all(plain) {
        part.to_string()
    } else if !part.contains(['"', '$', '`', '\\', '!']) {
        format!("\"{part}\"")
    } else {
        format!("'{}'", part.replace('\'', r"'\''"))
    }
}

/// A well-known ACP agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    /// Shown when `program` is not found on `PATH`.
    pub install_hint: &'static str,
}

impl AgentPreset {
    pub fn command(&self) -> AgentCommand {
        AgentCommand::new(self.program, self.args.iter().copied())
    }
}

/// Built-in presets. Each agent keeps its own sign-in; Doc Editor never sees credentials.
pub const PRESETS: &[AgentPreset] = &[
    AgentPreset {
        id: "antigravity",
        name: "Antigravity",
        program: "agy",
        args: &["acp"],
        install_hint: "Install the Antigravity CLI and sign in once by running `agy`.",
    },
    AgentPreset {
        id: "gemini",
        name: "Gemini CLI",
        program: "gemini",
        args: &["--acp"],
        install_hint: "Install Gemini CLI (`npm install -g @google/gemini-cli`) and sign in once by running `gemini`.",
    },
    AgentPreset {
        id: "claude",
        name: "Claude Code",
        program: "claude-agent-acp",
        args: &[],
        install_hint: "Install Claude Code and its ACP adapter (`npm install -g @agentclientprotocol/claude-agent-acp`), then sign in once by running `claude`.",
    },
];

pub fn preset_by_id(id: &str) -> Option<&'static AgentPreset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// How to start an agent without the settings in its working folder (the vault's own
/// `.claude/` or `.gemini/` config), for the agents that have a way.
#[derive(Debug, Clone, PartialEq)]
pub struct WithoutProjectSettings {
    /// Variables to set for the agent process.
    pub env: Vec<(OsString, OsString)>,
    /// `session/new`'s `_meta`.
    pub session_meta: Option<crate::acp::Meta>,
    /// What still applies, in plain words.
    pub caveat: &'static str,
    /// The agents (as `initialize` names them) known to honour the way above, from which
    /// version: any other, or one that doesn't say, is stopped before its session starts.
    pub requires: AgentRequirement,
}

/// Agents known to honour a way of starting without their folder's settings: `(name, minimum
/// version)` as their `initialize` response's `agentInfo` gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentRequirement {
    /// The agent's name in sentences.
    pub agent: &'static str,
    pub known: &'static [(&'static str, (u64, u64, u64))],
}

/// `major.minor.patch` of `version` (a pre-release or build suffix ignored); `None` if it
/// isn't one.
pub fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let core = version
        .trim()
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (
        parts.next()??,
        parts.next()??,
        parts.next().unwrap_or(Some(0))?,
    );
    parts.next().is_none().then_some(v)
}

impl AgentRequirement {
    /// Whether the agent that called itself `name` at `version` is one of [`Self::known`],
    /// recent enough. An unknown agent, or one with no version, isn't.
    pub fn met_by(&self, name: &str, version: Option<&str>) -> bool {
        let Some(version) = version.and_then(parse_version) else {
            return false;
        };
        self.known
            .iter()
            .any(|(known, min)| *known == name && version >= *min)
    }
}

/// Claude Code's ACP adapter, by its package names (old and new). The old one, before 0.11.0,
/// ignores `_meta.claudeCode.options`.
const CLAUDE_ADAPTERS: AgentRequirement = AgentRequirement {
    agent: "Claude Code",
    known: &[
        ("@agentclientprotocol/claude-agent-acp", (0, 0, 0)),
        ("claude-agent-acp", (0, 0, 0)),
        ("@zed-industries/claude-code-acp", (0, 11, 0)),
        ("claude-code-acp", (0, 11, 0)),
    ],
};

/// Gemini CLI, which reads `GEMINI_CLI_TRUST_WORKSPACE` from 0.40.0 (and before it trusts any
/// folder it runs in without a terminal).
const GEMINI_CLI: AgentRequirement = AgentRequirement {
    agent: "Gemini CLI",
    known: &[("gemini-cli", (0, 40, 0))],
};

/// `program`'s file name, lowercased, without a Windows launcher extension (the rule
/// `doc_storage`'s agent families follow too).
fn program_stem(program: &str) -> String {
    let name = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".ps1"] {
        if let Some(stem) = name.strip_suffix(ext) {
            return stem.to_owned();
        }
    }
    name
}

/// How `command`'s agent starts without the vault's settings, by its program's name:
///
/// - Claude Code's ACP adapter (`claude-agent-acp`): `session/new` asks for the user's own
///   settings only (`_meta.claudeCode.options.settingSources = ["user"]`), so the project's
///   settings files, and the hooks, helpers and MCP servers they name, aren't loaded.
/// - Gemini CLI: `GEMINI_CLI_TRUST_WORKSPACE=false` treats the folder as untrusted, which
///   drops its workspace settings (and their MCP servers and `.env`).
/// - Anything else: no known way (`None`).
///
/// Gemini CLI started with `--skip-trust` trusts the folder whatever the variable says: it has
/// no way then. Either way only the versions in [`WithoutProjectSettings::requires`] are
/// let start a session.
pub fn without_project_settings(command: &AgentCommand) -> Option<WithoutProjectSettings> {
    match program_stem(&command.program).as_str() {
        "claude-agent-acp" | "claude-code-acp" => {
            // `strictMcpConfig`: only the MCP servers `session/new` lists (the editor's own),
            // none from `.mcp.json` or agent definitions in the vault.
            let meta = serde_json::json!({"claudeCode": {"options": {
                "settingSources": ["user"],
                "strictMcpConfig": true,
            }}});
            Some(WithoutProjectSettings {
                env: Vec::new(),
                session_meta: meta.as_object().cloned(),
                caveat: "Claude Code loads only your own settings and none of the vault's MCP \
                         servers. Its ACP adapter may still read some values, such as \
                         permission rules, from the vault's settings files.",
                requires: CLAUDE_ADAPTERS,
            })
        }
        "gemini"
            if !command
                .args
                .iter()
                .any(|a| a == "--skip-trust" || a.starts_with("--skip-trust=")) =>
        {
            Some(WithoutProjectSettings {
                env: vec![("GEMINI_CLI_TRUST_WORKSPACE".into(), "false".into())],
                session_meta: None,
                caveat: "Gemini CLI treats the vault as an untrusted folder. It may still read \
                         instruction files such as GEMINI.md, and a .env file in the vault or a \
                         folder above it can still set GEMINI_API_KEY, GOOGLE_API_KEY and \
                         GOOGLE_CLOUD_PROJECT.",
                requires: GEMINI_CLI,
            })
        }
        _ => None,
    }
}

/// Locate `program` the way a shell would: as-is when it contains a path separator, otherwise
/// in each directory of `path_env` (or this process's `PATH`).
///
/// On Windows only `PATHEXT` names are accepted (`gemini.cmd`, `agy.exe`, …). npm installs an
/// extensionless POSIX shell script next to each `.cmd` shim, and launching that file fails with
/// "not a valid Win32 application", so the bare name is never chosen unless it already carries a
/// `PATHEXT` extension.
pub fn find_program(program: &str, path_env: Option<&OsStr>) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    let pathext = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
    } else {
        String::new()
    };
    let names = candidate_names(program, cfg!(windows), &pathext);
    let as_path = Path::new(program);
    if as_path.components().count() > 1 || as_path.is_absolute() {
        let dir = as_path.parent().unwrap_or(Path::new(""));
        return names
            .iter()
            .map(|n| dir.join(Path::new(n).file_name().unwrap_or_default()))
            .find(|p| is_executable_file(p));
    }
    let owned_path;
    let path_env = match path_env {
        Some(p) => p,
        None => {
            owned_path = std::env::var_os("PATH")?;
            owned_path.as_os_str()
        }
    };
    for dir in std::env::split_paths(path_env) {
        for name in &names {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// File names to try for `program`: itself on Unix; on Windows, itself only if it already ends
/// in a `PATHEXT` extension, otherwise `program` + each `PATHEXT` extension.
fn candidate_names(program: &str, windows: bool, pathext: &str) -> Vec<String> {
    if !windows {
        return vec![program.to_string()];
    }
    let exts: Vec<String> = pathext
        .split(';')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let has_known_ext = Path::new(program)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| exts.contains(&format!(".{}", e.to_ascii_lowercase())));
    if has_known_ext {
        vec![program.to_string()]
    } else {
        exts.iter().map(|e| format!("{program}{e}")).collect()
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Most bytes read from the login shell (profiles can be chatty).
const MAX_SHELL_OUTPUT: u64 = 256 * 1024;

/// Flags for asking `shell` to print its environment and exit.
///
/// bash and zsh run interactive + login so `~/.bashrc` / `~/.zshrc` (where nvm, fnm, cargo and
/// friends usually add themselves) are read; csh-family shells accept `-l` only on its own, so
/// they run plain `-c`.
fn shell_args(shell_name: &str) -> &'static [&'static str] {
    match shell_name {
        "bash" | "zsh" => &["-i", "-l", "-c"],
        "tcsh" | "csh" => &["-c"],
        _ => &["-l", "-c"],
    }
}

/// Extract `PATH` from `env` output (`NAME=value` per line). Works whatever the shell's own list
/// syntax is (fish's `$PATH` is a list, but the exported variable is `:`-separated).
fn parse_env_path(output: &[u8]) -> Option<OsString> {
    let text = String::from_utf8_lossy(output);
    let value = text
        .lines()
        .filter_map(|line| line.strip_prefix("PATH="))
        .next_back()?
        .trim();
    (!value.is_empty() && value.contains('/')).then(|| OsString::from(value))
}

/// The `PATH` of the user's login shell (macOS/Linux).
///
/// Apps launched from Finder, the Dock or a desktop launcher inherit a minimal `PATH`
/// (`/usr/bin:/bin:…`), so CLIs installed with Homebrew, npm/nvm or `~/.local/bin` would not be
/// found. This runs `$SHELL … -c /usr/bin/env` once, with a timeout, and returns `None` on any
/// failure (callers then fall back to the process `PATH`).
pub fn login_shell_path() -> Option<OsString> {
    if cfg!(windows) {
        return None;
    }
    let shell = std::env::var_os("SHELL")
        .filter(|s| Path::new(s).is_absolute())
        .unwrap_or_else(|| "/bin/sh".into());
    let name = Path::new(&shell)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut child = Command::new(&shell)
        .args(shell_args(&name))
        .arg("/usr/bin/env")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut out = Vec::new();
        let _ = std::io::Read::read_to_end(
            &mut std::io::Read::take(stdout, MAX_SHELL_OUTPUT),
            &mut out,
        );
        let _ = tx.send(out);
    });
    let out = match rx.recv_timeout(Duration::from_secs(4)) {
        Ok(out) => out,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    };
    let _ = child.wait();
    parse_env_path(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_and_gemini_can_start_without_the_vault_settings() {
        let skip = |program: &str| without_project_settings(&AgentCommand::new(program, ["x"]));
        let claude = preset_by_id("claude").unwrap().command();
        let meta = without_project_settings(&claude)
            .unwrap()
            .session_meta
            .unwrap();
        assert_eq!(
            serde_json::Value::Object(meta),
            serde_json::json!({"claudeCode": {"options": {
                "settingSources": ["user"],
                "strictMcpConfig": true,
            }}})
        );
        for program in [
            "/opt/x/claude-agent-acp",
            r"C:\npm\claude-agent-acp.cmd",
            "Claude-Code-ACP.exe",
        ] {
            let s = skip(program).unwrap();
            assert!(s.session_meta.is_some() && s.env.is_empty(), "{program}");
        }
        let gemini = without_project_settings(&preset_by_id("gemini").unwrap().command()).unwrap();
        assert_eq!(
            gemini.env,
            [(
                OsString::from("GEMINI_CLI_TRUST_WORKSPACE"),
                OsString::from("false")
            )]
        );
        assert!(gemini.session_meta.is_none());
        assert!(
            without_project_settings(&preset_by_id("antigravity").unwrap().command()).is_none()
        );
        for program in ["my-agent", "claude", "gemini-cli", ""] {
            assert!(skip(program).is_none(), "{program}");
        }
        // `--skip-trust` makes Gemini CLI trust the folder whatever the variable says.
        for args in [
            &["--acp", "--skip-trust"][..],
            &["--skip-trust=true", "--acp"],
        ] {
            assert!(
                without_project_settings(&AgentCommand::new("gemini", args.iter().copied()))
                    .is_none()
            );
        }
    }

    /// Only the agents known to honour the way of skipping, recent enough, may start a session
    /// with it; an unknown one, or one that gives no version, may not.
    #[test]
    fn skipping_needs_a_known_agent_version() {
        let claude = without_project_settings(&preset_by_id("claude").unwrap().command())
            .unwrap()
            .requires;
        assert!(claude.met_by("@agentclientprotocol/claude-agent-acp", Some("0.120.1")));
        assert!(claude.met_by("@zed-industries/claude-code-acp", Some("0.11.0")));
        assert!(claude.met_by("@zed-industries/claude-code-acp", Some("v0.12.0-beta.1")));
        assert!(!claude.met_by("@zed-industries/claude-code-acp", Some("0.10.0")));
        assert!(!claude.met_by("@zed-industries/claude-code-acp", None));
        assert!(!claude.met_by("@zed-industries/claude-code-acp", Some("new")));
        assert!(!claude.met_by("fake-agent", Some("9.9.9")));
        let gemini = without_project_settings(&preset_by_id("gemini").unwrap().command())
            .unwrap()
            .requires;
        assert!(gemini.met_by("gemini-cli", Some("0.40.0")));
        assert!(gemini.met_by("gemini-cli", Some("0.74.1")));
        assert!(!gemini.met_by("gemini-cli", Some("0.39.9")));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn display_quotes_arguments_with_spaces() {
        let cmd = AgentCommand::new("/opt/my agent/bin", ["--acp", "two words"]);
        assert_eq!(cmd.display(), "\"/opt/my agent/bin\" --acp \"two words\"");
        let cmd = AgentCommand::new("agent", ["login", "$(touch x)", "a'b\"c", "", "x;y"]);
        assert_eq!(
            cmd.display(),
            r#"agent login '$(touch x)' 'a'\''b"c' "" "x;y""#
        );
        assert_eq!(
            preset_by_id("gemini").unwrap().command().display(),
            "gemini --acp"
        );
    }

    #[cfg(unix)]
    #[test]
    fn find_program_searches_the_given_path_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let bin = dir.path().join("my-agent");
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let not_exec = dir.path().join("plain-file");
        std::fs::write(&not_exec, "x").unwrap();

        let path = std::env::join_paths([dir.path()]).unwrap();
        assert_eq!(find_program("my-agent", Some(&path)), Some(bin.clone()));
        assert_eq!(find_program("plain-file", Some(&path)), None);
        assert_eq!(find_program("missing", Some(&path)), None);
        assert_eq!(find_program(bin.to_str().unwrap(), None), Some(bin));
    }

    #[test]
    fn windows_lookup_prefers_pathext_shims_over_extensionless_scripts() {
        let pathext = ".COM;.EXE;.BAT;.CMD";
        assert_eq!(
            candidate_names("gemini", true, pathext),
            vec!["gemini.com", "gemini.exe", "gemini.bat", "gemini.cmd"]
        );
        assert_eq!(
            candidate_names("agent.CMD", true, pathext),
            vec!["agent.CMD"]
        );
        // A dot that is not a PATHEXT extension still gets one appended
        assert_eq!(candidate_names("my.agent", true, ".EXE")[0], "my.agent.exe");
        assert_eq!(candidate_names("gemini", false, pathext), vec!["gemini"]);
    }

    #[test]
    fn env_output_parsing_handles_noise_and_non_utf8() {
        let out =
            b"Welcome banner\n\xff\xfe garbage\nHOME=/Users/me\nPATH=/opt/homebrew/bin:/usr/bin\n";
        assert_eq!(
            parse_env_path(out),
            Some(OsString::from("/opt/homebrew/bin:/usr/bin"))
        );
        assert_eq!(parse_env_path(b"PATH=\nX=1\n"), None);
        assert_eq!(parse_env_path(b"nothing here"), None);
        assert_eq!(shell_args("fish"), ["-l", "-c"]);
        assert_eq!(shell_args("zsh"), ["-i", "-l", "-c"]);
        assert_eq!(shell_args("tcsh"), ["-c"]);
    }
}
