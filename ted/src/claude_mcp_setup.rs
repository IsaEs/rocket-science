//! Local configuration of the three fixed native developer-tool MCP servers.
//! Do not run `claude mcp get/list`: these may connect existing custom servers.
//! Inspect only target names, use Claude's own add command, never edit its JSON.
use crate::{background_process, config::TedConfig};
use anyhow::{Context, Result, bail};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{DeserializeSeed, IgnoredAny, MapAccess, Visitor},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

const MAX_CONFIG: u64 = 16 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);
const NAMES: [&str; 3] = ["ted", "radar", "pist"];

#[derive(Default)]
struct Slot(Option<Value>);
impl<'de> Deserialize<'de> for Slot {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        // Preserve presence even if a target entry is malformed/null. Other
        // named servers are ignored entirely by the enclosing serde struct.
        Ok(Self(Some(Value::deserialize(d)?)))
    }
}
#[derive(Default)]
struct TargetServers {
    ted: Slot,
    radar: Slot,
    pist: Slot,
}
impl<'de> Deserialize<'de> for TargetServers {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = TargetServers;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("MCP server map")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut m: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let mut result = TargetServers::default();
                while let Some(key) = m.next_key::<String>()? {
                    let canonical = key.to_ascii_lowercase();
                    let slot = match canonical.as_str() {
                        "ted" => &mut result.ted,
                        "radar" => &mut result.radar,
                        "pist" => &mut result.pist,
                        _ => {
                            m.next_value::<IgnoredAny>()?;
                            continue;
                        }
                    };
                    // Case-variant or duplicate names are custom/ambiguous, not
                    // "ours". Never ingest their credentials or add over them.
                    if key != canonical || slot.0.is_some() {
                        m.next_value::<IgnoredAny>()?;
                        slot.0 = Some(Value::Null);
                    } else {
                        *slot = m.next_value::<Slot>()?;
                    }
                }
                Ok(result)
            }
        }
        d.deserialize_map(V)
    }
}
impl TargetServers {
    fn get(&self, name: &str) -> Option<&Value> {
        match name {
            "ted" => self.ted.0.as_ref(),
            "radar" => self.radar.0.as_ref(),
            "pist" => self.pist.0.as_ref(),
            _ => None,
        }
    }
    fn names(&self) -> Vec<String> {
        NAMES
            .into_iter()
            .filter(|n| self.get(n).is_some())
            .map(String::from)
            .collect()
    }
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct ProjectConfig {
    #[serde(rename = "mcpServers")]
    servers: TargetServers,
}

#[derive(Default)]
struct FilteredConfig {
    user: TargetServers,
    project_collisions: Vec<String>,
}

fn path_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.trim_start_matches(r"\\?\")
            .replace('\\', "/")
            .to_ascii_lowercase()
    } else {
        text.into_owned()
    }
}
struct ProjectsSeed<'a>(&'a [String]);
impl<'de> DeserializeSeed<'de> for ProjectsSeed<'_> {
    type Value = Vec<String>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Self::Value, D::Error> {
        struct V<'a>(&'a [String]);
        impl<'de> Visitor<'de> for V<'_> {
            type Value = Vec<String>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("project map")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut m: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let mut names = Vec::new();
                while let Some(project) = m.next_key::<String>()? {
                    if self.0.contains(&path_key(Path::new(&project))) {
                        names.extend(m.next_value::<ProjectConfig>()?.servers.names());
                    } else {
                        m.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(names)
            }
        }
        d.deserialize_map(V(self.0))
    }
}
struct RootSeed<'a>(&'a [String]);
impl<'de> DeserializeSeed<'de> for RootSeed<'_> {
    type Value = FilteredConfig;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Self::Value, D::Error> {
        struct V<'a>(&'a [String]);
        impl<'de> Visitor<'de> for V<'_> {
            type Value = FilteredConfig;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("Claude user config object")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut m: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let mut result = FilteredConfig::default();
                let (mut user_seen, mut projects_seen) = (false, false);
                while let Some(k) = m.next_key::<String>()? {
                    match k.as_str() {
                        "mcpServers" => {
                            if user_seen {
                                return Err(serde::de::Error::duplicate_field("mcpServers"));
                            }
                            user_seen = true;
                            result.user = m.next_value()?;
                        }
                        "projects" => {
                            if projects_seen {
                                return Err(serde::de::Error::duplicate_field("projects"));
                            }
                            projects_seen = true;
                            result.project_collisions = m.next_value_seed(ProjectsSeed(self.0))?;
                        }
                        _ => {
                            m.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(result)
            }
        }
        d.deserialize_map(V(self.0))
    }
}
fn open_config(path: &Path) -> Result<Option<impl Read>> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => bail!("Claude yapılandırması okunamadı"),
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_CONFIG {
        bail!("Claude yapılandırması güvenli biçimde incelenemedi");
    }
    let file = File::open(path).map_err(|_| anyhow::anyhow!("Claude yapılandırması açılamadı"))?;
    Ok(Some(file.take(MAX_CONFIG + 1)))
}
fn read_typed<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    let Some(file) = open_config(path)? else {
        return Ok(T::default());
    };
    serde_json::from_reader(file).map_err(|_| {
        anyhow::anyhow!("Claude yapılandırması geçerli JSON değil; değişiklik yapılmadı")
    })
}
fn root_config(path: &Path, candidates: &[String]) -> Result<FilteredConfig> {
    let Some(file) = open_config(path)? else {
        return Ok(FilteredConfig::default());
    };
    let mut parser = serde_json::Deserializer::from_reader(file);
    let value = RootSeed(candidates)
        .deserialize(&mut parser)
        .map_err(|_| anyhow::anyhow!("Claude yapılandırması okunamadı veya geçerli JSON değil"))?;
    parser
        .end()
        .map_err(|_| anyhow::anyhow!("Claude yapılandırması geçerli JSON değil"))?;
    Ok(value)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ProfileSettings {
    env: ProfileEnv,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct ProfileEnv {
    #[serde(rename = "CLAUDE_CONFIG_DIR")]
    config_dir: Option<String>,
}

fn managed_dir() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\Program Files\ClaudeCode")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/ClaudeCode")
    } else {
        PathBuf::from("/etc/claude-code")
    }
}
fn profile_blocker(home: &Path) -> Result<Option<String>> {
    let is_custom =
        |s: &Path| !s.as_os_str().is_empty() && path_key(s) != path_key(&home.join(".claude"));
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|s| is_custom(Path::new(&s))) {
        return Ok(Some("Özel CLAUDE_CONFIG_DIR etkin; farklı profil dosyası güvenle belirlenemedi. Otomatik ekleme kapalı.".into()));
    }
    let managed = managed_dir();
    match std::fs::symlink_metadata(managed.join("managed-mcp.json")){
        Ok(_)=>return Ok(Some("Kurum tarafından yönetilen MCP dosyası var; kullanıcı kapsamına otomatik ekleme yapılmaz.".into())),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
        Err(_)=>return Ok(Some("Kurum MCP politikasının varlığı doğrulanamadı.".into())),
    }
    for path in [
        home.join(".claude/settings.json"),
        managed.join("managed-settings.json"),
    ] {
        let settings: ProfileSettings = read_typed(&path)?;
        if settings
            .env
            .config_dir
            .as_deref()
            .is_some_and(|s| is_custom(Path::new(s)))
        {
            return Ok(Some(
                "Claude ayarları özel bir yapılandırma dizini seçiyor; otomatik ekleme kapalı."
                    .into(),
            ));
        }
    }
    Ok(None)
}

fn local_absolute(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    true
}
fn native_file(path: &Path) -> bool {
    if !local_absolute(path)
        || !path.is_file()
        || path.canonicalize().ok().is_none_or(|p| !local_absolute(&p))
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
            return false;
        }
    }
    #[cfg(windows)]
    if !path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
    {
        return false;
    }
    true
}
fn names_for(tool: &str) -> Vec<String> {
    let mut names = vec![format!("{tool}{}", std::env::consts::EXE_SUFFIX)];
    if cfg!(windows) && tool != "claude" {
        names.push(format!("{tool}-windows-x86_64.exe"));
    }
    names
}
fn acceptable_name(path: &Path, name: &str) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|file| {
            names_for(name).iter().any(|n| {
                if cfg!(windows) {
                    file.eq_ignore_ascii_case(n)
                } else {
                    file == n
                }
            })
        })
}
fn find_program(name: &str, preferred_dir: &Path) -> Option<PathBuf> {
    for dir in std::iter::once(preferred_dir.to_path_buf()).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )) {
        if !local_absolute(&dir) {
            continue;
        }
        for filename in names_for(name) {
            let path = dir.join(filename);
            if native_file(&path) {
                return Some(path);
            }
        }
    }
    None
}

/// Resolved CLI invocation shared by MCP setup and the desktop PTY. npm's
/// Windows shim is never executed through cmd.exe: invoke its official installed
/// JS entry point with the resolved Node executable and discrete argv instead.
#[derive(Clone)]
pub struct ClaudeCli {
    pub program: PathBuf,
    pub prefix: Vec<PathBuf>,
}
impl ClaudeCli {
    fn native(program: PathBuf) -> Self {
        Self {
            program,
            prefix: Vec::new(),
        }
    }

    fn valid(&self) -> bool {
        native_file(&self.program)
            && text_path(&self.program).is_some()
            && self
                .prefix
                .iter()
                .all(|p| local_absolute(p) && p.is_file() && text_path(p).is_some())
    }

    fn display(&self) -> Option<String> {
        let mut value = text_path(&self.program)?;
        for path in &self.prefix {
            value.push_str(" · ");
            value.push_str(&text_path(path)?);
        }
        Some(value)
    }
}

#[cfg(any(windows, test))]
fn npm_cli(directory: &Path, node: Option<&Path>) -> Option<ClaudeCli> {
    if !local_absolute(directory) || !directory.join("claude.cmd").is_file() {
        return None;
    }
    let package = directory.join("node_modules/@anthropic-ai/claude-code");
    let root = package.canonicalize().ok()?;
    if !local_absolute(&root) {
        return None;
    }
    // Use the official package identity and fixed entry point, not arbitrary
    // executable text from a batch file or an untrusted project directory.
    #[derive(Deserialize)]
    struct Package {
        name: String,
        bin: Value,
    }
    let meta: Package =
        serde_json::from_reader(open_config(&package.join("package.json")).ok()??).ok()?;
    if meta.name != "@anthropic-ai/claude-code" {
        return None;
    }
    let entry = meta
        .bin
        .get("claude")
        .and_then(Value::as_str)
        .or_else(|| meta.bin.as_str())?
        .trim_start_matches("./");
    let path = match entry {
        "cli.js" | "bin/claude.exe" => package.join(entry).canonicalize().ok()?,
        _ => return None,
    };
    if !path.starts_with(&root) || !path.is_file() {
        return None;
    }
    let result = if entry == "bin/claude.exe" {
        ClaudeCli::native(path)
    } else {
        ClaudeCli {
            program: node.filter(|p| native_file(p))?.to_path_buf(),
            prefix: vec![path],
        }
    };
    result.valid().then_some(result)
}

pub fn discover_claude_cli(home: &Path) -> Option<ClaudeCli> {
    #[cfg(windows)]
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::env::split_paths(&path)
            .chain(std::iter::once(home.join(".local/bin")))
            .chain(std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("npm")));
        for dir in dirs {
            if !local_absolute(&dir) {
                continue;
            }
            // WindowsApps can expose the Claude Desktop GUI execution alias.
            // Do not select it in a terminal-only flow.
            if dir.components().any(|part| {
                part.as_os_str()
                    .to_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("WindowsApps"))
            }) {
                continue;
            }
            let native = dir.join("claude.exe");
            if native_file(&native) {
                return Some(ClaudeCli::native(native));
            }
            let node = find_program("node", &dir);
            if let Some(cli) = npm_cli(&dir, node.as_deref()) {
                return Some(cli);
            }
        }
        None
    }
    #[cfg(not(windows))]
    find_program("claude", &home.join(".local/bin")).map(ClaudeCli::native)
}

// Copilot is launched only with its existing account/policies. No MCP override,
// trust-folder, permission or sandbox flags are injected by TED.
#[cfg(any(windows, test))]
fn npm_copilot_cli(directory: &Path, node: &Path) -> Option<ClaudeCli> {
    if !local_absolute(directory) || !native_file(node) || !directory.join("copilot.cmd").is_file()
    {
        return None;
    }
    let package = directory.join("node_modules/@github/copilot");
    let root = package.canonicalize().ok()?;
    if !local_absolute(&root) {
        return None;
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        bin: Value,
    }
    let meta: Package =
        serde_json::from_reader(open_config(&package.join("package.json")).ok()??).ok()?;
    if meta.name != "@github/copilot"
        || meta
            .bin
            .get("copilot")
            .and_then(Value::as_str)
            .or_else(|| meta.bin.as_str())
            .map(|v| v.trim_start_matches("./"))
            != Some("npm-loader.js")
    {
        return None;
    }
    let script = package.join("npm-loader.js").canonicalize().ok()?;
    if !script.starts_with(&root) || !script.is_file() {
        return None;
    }
    let cli = ClaudeCli {
        program: node.to_path_buf(),
        prefix: vec![script],
    };
    cli.valid().then_some(cli)
}
pub fn discover_copilot_cli(home: &Path) -> Option<ClaudeCli> {
    #[cfg(windows)]
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::env::split_paths(&path)
            .chain(std::iter::once(home.join(".local/bin")))
            .chain(std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("npm")));
        for dir in dirs {
            if !local_absolute(&dir) {
                continue;
            }
            let native = dir.join("copilot.exe");
            if native_file(&native) {
                return Some(ClaudeCli::native(native));
            }
            if let Some(node) = find_program("node", &dir)
                && let Some(cli) = npm_copilot_cli(&dir, &node)
            {
                return Some(cli);
            }
        }
        None
    }
    #[cfg(not(windows))]
    find_program("copilot", &home.join(".local/bin")).map(ClaudeCli::native)
}

struct SetupEnv {
    home: PathBuf,
    ted_config: PathBuf,
    radar_cwd: PathBuf,
    pist_home: Option<PathBuf>,
    claude: Option<ClaudeCli>,
    ted: Option<PathBuf>,
    radar: Option<PathBuf>,
    pist: Option<PathBuf>,
    blocker: Option<String>,
    guard_profile: bool,
}
impl SetupEnv {
    fn discover(config: &TedConfig, config_path: &Path, cwd: &Path) -> Result<Self> {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .filter(|p| local_absolute(p) && p.is_dir())
            .context("Kullanıcı ana dizini doğrulanamadı")?;
        let ted_config = std::path::absolute(config_path)?;
        let radar_cwd = std::path::absolute(cwd)?;
        let self_path = std::env::current_exe()?;
        let sibling = self_path
            .parent()
            .context("TED program dizini bulunamadı")?;
        let ted = if native_file(&self_path) && acceptable_name(&self_path, "ted") {
            Some(self_path.clone())
        } else {
            None
        };
        let configured = &config.radar.executable;
        let radar = if configured.components().count() == 1 && !configured.is_absolute() {
            if acceptable_name(configured, "radar")
                || cfg!(windows) && configured == Path::new("radar")
            {
                find_program("radar", sibling)
            } else {
                None
            }
        } else {
            let path = if configured.is_absolute() {
                configured.clone()
            } else {
                radar_cwd.join(configured)
            };
            (native_file(&path) && acceptable_name(&path, "radar")).then_some(path)
        };
        let pist_home = match std::env::var_os("PIST_HOME") {
            Some(path) => Some(PathBuf::from(path)).filter(|p| local_absolute(p)),
            None => Some(home.join(".pist")),
        };
        let blocker = profile_blocker(&home)?;
        Ok(Self {
            claude: discover_claude_cli(&home),
            ted,
            radar,
            pist: find_program("pist", sibling),
            home,
            ted_config,
            radar_cwd,
            pist_home,
            blocker,
            guard_profile: true,
        })
    }

    fn current_project_paths(&self) -> Vec<PathBuf> {
        let cwd = &self.radar_cwd;
        let mut roots = vec![cwd.clone()];
        if let Some(root) = cwd.ancestors().find(|p| p.join(".git").exists())
            && root != cwd
        {
            roots.push(root.to_path_buf());
        }
        roots
    }
    fn config(&self) -> Result<FilteredConfig> {
        let roots = self.current_project_paths();
        let keys = roots
            .iter()
            .flat_map(|p| {
                std::iter::once(path_key(p)).chain(p.canonicalize().ok().map(|p| path_key(&p)))
            })
            .collect::<Vec<_>>();
        let mut cfg = root_config(&self.home.join(".claude.json"), &keys)?;
        for root in roots {
            let project: ProjectConfig = read_typed(&root.join(".mcp.json"))?;
            cfg.project_collisions.extend(project.servers.names());
        }
        Ok(cfg)
    }
}

#[derive(Clone, Serialize, PartialEq, Eq)]
pub struct ServerSpec {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}
fn text_path(path: &Path) -> Option<String> {
    path.to_str()
        .filter(|s| !s.contains("${") && !s.chars().any(char::is_control))
        .map(String::from)
}
impl ServerSpec {
    fn matches(&self, entry: &Value) -> bool {
        let Some(obj) = entry.as_object() else {
            return false;
        };
        if obj
            .keys()
            .any(|k| !["type", "command", "args", "env"].contains(&k.as_str()))
        {
            return false;
        }
        if obj.get("type").is_some_and(|v| v.as_str() != Some("stdio")) {
            return false;
        }
        if obj.get("command").and_then(Value::as_str) != Some(&self.command) {
            return false;
        }
        if obj.get("args") != Some(&serde_json::json!(self.args)) {
            return false;
        }
        obj.get("env").map_or(self.env.is_empty(), |env| {
            env == &serde_json::json!(self.env)
        })
    }
    fn cli_args(&self, name: &str) -> Vec<String> {
        let mut args = vec!["mcp".into(), "add".into(), "--scope".into(), "user".into()];
        for (k, v) in &self.env {
            args.extend(["--env".into(), format!("{k}={v}")]);
        }
        args.extend([
            "--transport".into(),
            "stdio".into(),
            name.into(),
            "--".into(),
            self.command.clone(),
        ]);
        args.extend(self.args.clone());
        args
    }
}
#[derive(Clone, Serialize, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub status: &'static str,
    pub detail: String,
    pub spec: Option<ServerSpec>,
    pub config_hint: Option<String>,
}
#[derive(Serialize)]
pub struct Preview {
    pub scope: &'static str,
    pub claude: Option<String>,
    pub rows: Vec<Row>,
    pub blocker: Option<String>,
    pub can_apply: bool,
    pub health_checked: bool,
    pub preview_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplyRequest {
    pub preview_id: String,
    pub confirmed: bool,
}
#[derive(Serialize)]
pub struct ApplyResult {
    pub added: Vec<String>,
    pub issues: Vec<String>,
    pub preview: Preview,
}

fn build_spec(
    program: Option<&Path>,
    args: Option<Vec<String>>,
    env: BTreeMap<String, String>,
) -> Option<ServerSpec> {
    let program = program.filter(|p| native_file(p))?;
    Some(ServerSpec {
        command: text_path(program)?,
        args: args?,
        env,
    })
}
fn preview_env(env: &SetupEnv) -> Result<Preview> {
    let profile_problem = if env.guard_profile {
        profile_blocker(&env.home)?
    } else {
        None
    };
    let mut blocker = env.blocker.clone().or(profile_problem.clone());
    if env.claude.as_ref().is_none_or(|cli| !cli.valid()) {
        blocker.get_or_insert(
            "Claude CLI bulunamadı. Native veya npm Claude CLI kurulumu ve PATH’i kontrol edin."
                .into(),
        );
    }
    // For custom/managed profiles do not inspect a different user's/default
    // file at all. Unknown configuration must fail closed.
    let profile_safe = env.blocker.is_none() && profile_problem.is_none();
    let cfg = if profile_safe {
        env.config()?
    } else {
        FilteredConfig::default()
    };
    let cwd = local_absolute(&env.radar_cwd)
        .then(|| text_path(&env.radar_cwd))
        .flatten()
        .filter(|_| env.radar_cwd.is_dir());
    let config = local_absolute(&env.ted_config)
        .then(|| text_path(&env.ted_config))
        .flatten()
        .filter(|_| env.ted_config.is_file());
    let ted_args = config.as_ref().zip(cwd.as_ref()).map(|(c, d)| {
        vec![
            "mcp".into(),
            "--config".into(),
            c.clone(),
            "--cwd".into(),
            d.clone(),
        ]
    });
    let radar_args = cwd
        .as_ref()
        .map(|d| vec!["mcp".into(), "--cwd".into(), d.clone()]);
    let pist_env = env
        .pist_home
        .as_deref()
        .and_then(text_path)
        .map(|home| BTreeMap::from([("PIST_HOME".into(), home)]));
    let specs = [
        (
            "ted",
            build_spec(env.ted.as_deref(), ted_args, BTreeMap::new()),
            Some(env.ted_config.clone()),
        ),
        (
            "radar",
            build_spec(env.radar.as_deref(), radar_args, BTreeMap::new()),
            Some(if env.radar_cwd.join("settings.json").exists() {
                env.radar_cwd.join("settings.json")
            } else {
                env.home.join(".radar/settings.json")
            }),
        ),
        (
            "pist",
            pist_env.and_then(|e| build_spec(env.pist.as_deref(), Some(vec!["mcp".into()]), e)),
            env.pist_home.as_ref().map(|p| p.join("pist.toml")),
        ),
    ];
    let mut rows = Vec::new();
    for (name, spec, settings) in specs {
        let (status, mut detail) = if !profile_safe {
            (
                "unavailable",
                "Önce Claude profil engelini çözün.".to_owned(),
            )
        } else if cfg.project_collisions.iter().any(|n| n == name) {
            (
                "conflict",
                "Geçerli çalışma/proje kapsamında aynı adlı kayıt var; korunuyor.".to_owned(),
            )
        } else if spec.is_none() {
            (
                "unavailable",
                "Native program veya gerekli mutlak ayar/dizin bulunamadı.".to_owned(),
            )
        } else if let Some(existing) = cfg.user.get(name) {
            if spec.as_ref().is_some_and(|s| s.matches(existing)) {
                (
                    "configured",
                    "Kullanıcı kapsamındaki kayıt beklenen komutla aynı.".to_owned(),
                )
            } else {
                (
                    "conflict",
                    "Kullanıcı kapsamındaki farklı aynı adlı kayıt korunuyor.".to_owned(),
                )
            }
        } else {
            ("missing", "Kullanıcı kapsamında eklenebilir.".to_owned())
        };
        if let Some(p) = &settings
            && !p.is_file()
        {
            detail.push_str(" Araç ayar dosyası henüz bulunamadı; bağlantı denetlenmedi.");
        }
        rows.push(Row {
            name: name.into(),
            status,
            detail,
            spec,
            config_hint: settings.as_deref().and_then(text_path),
        });
    }
    let can_apply = blocker.is_none() && rows.iter().any(|r| r.status == "missing");
    let mut result = Preview {
        scope: "user",
        claude: env.claude.as_ref().and_then(ClaudeCli::display),
        rows,
        blocker,
        can_apply,
        health_checked: false,
        preview_id: String::new(),
    };
    let sha = Sha256::digest(serde_json::to_vec(&result)?);
    result.preview_id = format!("{sha:x}");
    Ok(result)
}

pub fn preview(config: &TedConfig, path: &Path, cwd: &Path) -> Result<Preview> {
    preview_env(&SetupEnv::discover(config, path, cwd)?)
}

async fn add_command(claude: &ClaudeCli, home: &Path, name: &str, spec: &ServerSpec) -> Result<()> {
    let mut cmd = background_process::async_command(&claude.program);
    cmd.args(&claude.prefix)
        .args(spec.cli_args(name))
        .current_dir(home)
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("DISABLE_TELEMETRY", "1")
        .env("DISABLE_ERROR_REPORTING", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|_| anyhow::anyhow!("Claude Code MCP ekleme komutu başlatılamadı"))?;
    let status = tokio::time::timeout(TIMEOUT, child.wait())
        .await
        .map_err(|_| anyhow::anyhow!("Claude Code MCP ekleme zaman aşımına uğradı"))?
        .map_err(|_| anyhow::anyhow!("Claude Code MCP ekleme sonucu okunamadı"))?;
    if !status.success() {
        bail!("Claude Code ekleme komutunu kabul etmedi");
    }
    Ok(())
}

async fn apply_env(env: &SetupEnv, state_dir: &Path, request: ApplyRequest) -> Result<ApplyResult> {
    if !request.confirmed {
        bail!("MCP yapılandırması için açık kullanıcı onayı gerekli");
    }
    // Keep the actual owner guard until the complete verified setup ends.
    // Don't block a Tokio worker if another local setup is already running.
    let _lock = crate::file_lock::FileLock::try_acquire(&state_dir.join("claude-mcp-setup.lock"))?
        .context("Bir MCP kurulumu zaten çalışıyor")?;
    let before = preview_env(env)?;
    if before.preview_id != request.preview_id {
        bail!("Önizleme değişti; yeniden kontrol edip onaylayın");
    }
    if let Some(b) = before.blocker {
        bail!("{b}");
    }
    let claude = env
        .claude
        .as_ref()
        .filter(|cli| cli.valid())
        .context("Claude CLI bulunamadı")?;
    let mut added = Vec::new();
    let mut issues = Vec::new();
    for row in before.rows.iter().filter(|r| r.status == "missing") {
        let current = preview_env(env)?;
        let selected = current.rows.iter().find(|r| r.name == row.name).unwrap();
        if current.blocker.is_some() || selected.status != "missing" || selected.spec != row.spec {
            issues.push(format!("{}: Önizleme değişti, eklenmedi.", row.name));
            continue;
        }
        let spec = row.spec.as_ref().unwrap();
        let command_result = add_command(claude, &env.home, &row.name, spec).await;
        // Verify even on timeout/error: the CLI may have written already.
        let after = preview_env(env)?;
        if after
            .rows
            .iter()
            .any(|r| r.name == row.name && r.status == "configured")
        {
            added.push(row.name.clone());
        } else {
            issues.push(format!(
                "{}: {}. Mevcut kayıt silinmedi.",
                row.name,
                command_result
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "Beklenen kayıt doğrulanamadı".into())
            ));
        }
    }
    Ok(ApplyResult {
        added,
        issues,
        preview: preview_env(env)?,
    })
}

pub async fn apply(
    config: &TedConfig,
    path: &Path,
    cwd: &Path,
    state_dir: &Path,
    request: ApplyRequest,
) -> Result<ApplyResult> {
    if !request.confirmed {
        bail!("MCP yapılandırması için açık kullanıcı onayı gerekli");
    }
    apply_env(&SetupEnv::discover(config, path, cwd)?, state_dir, request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(root: &Path, compile_cli: bool) -> SetupEnv {
        let home = root.join("home with spaces");
        let bin = root.join("native folder");
        let cwd = root.join("radar workspace");
        let pist_home = home.join(".pist");
        for dir in [&home, &bin, &cwd, &pist_home] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let config = root.join("ted settings.toml");
        std::fs::write(&config, "fixture only").unwrap();
        std::fs::write(cwd.join("settings.json"), "fixture only").unwrap();
        std::fs::write(pist_home.join("pist.toml"), "fixture only").unwrap();
        let paths = NAMES
            .iter()
            .map(|name| bin.join(&names_for(name)[0]))
            .collect::<Vec<_>>();
        let claude = bin.join(&names_for("claude")[0]);
        if compile_cli {
            let source =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-claude-mcp.rs");
            let ok = std::process::Command::new(
                std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()),
            )
            .arg(&source)
            .arg("-o")
            .arg(&claude)
            .status()
            .unwrap();
            assert!(ok.success());
        } else {
            std::fs::write(&claude, "fixture").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        for path in &paths {
            std::fs::copy(&claude, path).unwrap();
        }
        SetupEnv {
            home,
            ted_config: config,
            radar_cwd: cwd,
            pist_home: Some(pist_home),
            claude: Some(ClaudeCli::native(claude)),
            ted: Some(paths[0].clone()),
            radar: Some(paths[1].clone()),
            pist: Some(paths[2].clone()),
            blocker: None,
            guard_profile: false,
        }
    }
    fn get<'a>(preview: &'a Preview, name: &str) -> &'a Row {
        preview.rows.iter().find(|r| r.name == name).unwrap()
    }

    #[test]
    fn filtered_preview_never_exposes_existing_custom_entries() {
        let t = tempfile::tempdir().unwrap();
        let env = fixture(t.path(), false);
        let path = env.home.join(".claude.json");
        let raw = json!({"account":{"secret":"NEVER_PRINT_ACCOUNT"},"projects":{
            env.radar_cwd.to_str().unwrap():{"mcpServers":{"radar":{"command":"custom","env":{"SECRET":"NEVER_PRINT_PROJECT"}}}},
            "unrelated": {"mcpServers": "malformed unrelated project must be ignored"}
        },"mcpServers":{"ted":{"type":"http","url":"https://example.invalid/NEVER_PRINT_TOKEN"},
            "unrelated":{"env":{"TOKEN":"NEVER_PRINT_UNRELATED"}},"pist":null}});
        std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        let preview = preview_env(&env).unwrap();
        assert_eq!(get(&preview, "ted").status, "conflict");
        assert_eq!(get(&preview, "radar").status, "conflict");
        assert_eq!(get(&preview, "pist").status, "conflict");
        assert!(!preview.can_apply);
        // A case-variant key must not be duplicated with a lower-case alias.
        std::fs::write(
            &path,
            r#"{"mcpServers":{"TED":{"command":"NEVER_PRINT_CASE"}}}"#,
        )
        .unwrap();
        let variant = preview_env(&env).unwrap();
        assert_eq!(get(&variant, "ted").status, "conflict");
        assert!(
            !serde_json::to_string(&variant)
                .unwrap()
                .contains("NEVER_PRINT_CASE")
        );
        std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();

        let exposed = serde_json::to_string(&preview).unwrap();
        assert!(!exposed.contains("NEVER_PRINT"));
        assert!(!exposed.contains("example.invalid"));
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap(),
            raw
        );
        // Project-scoped .mcp.json name conflict is also preserved, not inspected elsewhere.
        std::fs::write(&path, r#"{"mcpServers":{}}"#).unwrap();
        std::fs::write(env.radar_cwd.join(".mcp.json"),r#"{"mcpServers":{"ted":{"command":"unrelated","env":{"SECRET":"NEVER_PRINT_PROJECT_FILE"}}}}"#).unwrap();
        let p = preview_env(&env).unwrap();
        assert_eq!(get(&p, "ted").status, "conflict");
        assert_eq!(get(&p, "radar").status, "missing");
        assert!(!serde_json::to_string(&p).unwrap().contains("NEVER_PRINT"));
    }

    #[test]
    fn copilot_npm_cli_resolves_only_known_official_loader() {
        let t = tempfile::tempdir().unwrap();
        let env = fixture(t.path(), false);
        let node = env.claude.unwrap().program;
        let dir = t.path().join("npm path & space");
        let package = dir.join("node_modules/@github/copilot");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(dir.join("copilot.cmd"), "not executed").unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@github/copilot","bin":{"copilot":"npm-loader.js"}}"#,
        )
        .unwrap();
        std::fs::write(package.join("npm-loader.js"), "fixture only").unwrap();
        let cli = npm_copilot_cli(&dir, &node).unwrap();
        assert_eq!(cli.program, node);
        assert_eq!(
            cli.prefix,
            vec![package.join("npm-loader.js").canonicalize().unwrap()]
        );
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@github/copilot","bin":{"copilot":"../../arbitrary.js"}}"#,
        )
        .unwrap();
        assert!(npm_copilot_cli(&dir, &node).is_none());
    }

    #[tokio::test]
    async fn npm_cli_uses_node_and_official_entrypoint_without_shell() {
        let t = tempfile::tempdir().unwrap();
        let mut env = fixture(t.path(), true);
        let node = env.claude.as_ref().unwrap().program.clone();
        let shim = t.path().join("npm folder & #");
        let package = shim.join("node_modules/@anthropic-ai/claude-code");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(shim.join("claude.cmd"), "must not execute").unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@anthropic-ai/claude-code","bin":{"claude":"cli.js"}}"#,
        )
        .unwrap();
        std::fs::write(package.join("cli.js"), "fixture").unwrap();
        let cli = npm_cli(&shim, Some(&node)).unwrap();
        assert_eq!(cli.program, node);
        assert_eq!(
            cli.prefix,
            vec![package.join("cli.js").canonicalize().unwrap()]
        );
        env.claude = Some(cli);
        let before = preview_env(&env).unwrap();
        assert!(before.can_apply);
        let result = apply_env(
            &env,
            t.path(),
            ApplyRequest {
                preview_id: before.preview_id,
                confirmed: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(result.added.len(), 3);
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"other","bin":{"claude":"cli.js"}}"#,
        )
        .unwrap();
        assert!(npm_cli(&shim, Some(&node)).is_none());
        std::fs::create_dir_all(package.join("bin")).unwrap();
        std::fs::copy(&node, package.join("bin/claude.exe")).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@anthropic-ai/claude-code","bin":{"claude":"bin/claude.exe"}}"#,
        )
        .unwrap();
        let native = npm_cli(&shim, None).unwrap();
        assert!(native.prefix.is_empty());
        assert_eq!(
            native.program,
            package.join("bin/claude.exe").canonicalize().unwrap()
        );
    }

    #[tokio::test]
    async fn native_fake_cli_adds_only_missing_verified_entries_and_is_idempotent() {
        let t = tempfile::tempdir().unwrap();
        let env = fixture(t.path(), true);
        let path = env.home.join(".claude.json");
        let original = r#"{"mcpServers":{"custom":{"type":"stdio","command":"do-not-run","env":{"TOKEN":"NEVER_PRINT"}}},"projects":{"unrelated":{"mcpServers":"malformed unrelated project must not be read"}}}"#;
        std::fs::write(&path, original).unwrap();
        let before = preview_env(&env).unwrap();
        assert!(before.can_apply);
        assert!(!before.health_checked);
        assert_eq!(
            get(&before, "ted").spec.as_ref().unwrap().args,
            vec![
                "mcp",
                "--config",
                env.ted_config.to_str().unwrap(),
                "--cwd",
                env.radar_cwd.to_str().unwrap()
            ]
        );
        assert_eq!(
            get(&before, "radar").spec.as_ref().unwrap().args,
            vec!["mcp", "--cwd", env.radar_cwd.to_str().unwrap()]
        );
        assert_eq!(
            get(&before, "pist").spec.as_ref().unwrap().env["PIST_HOME"],
            env.pist_home.as_ref().unwrap().to_str().unwrap()
        );
        assert!(
            apply_env(
                &env,
                t.path(),
                ApplyRequest {
                    preview_id: before.preview_id.clone(),
                    confirmed: false
                }
            )
            .await
            .is_err()
        );
        assert!(!env.home.join("fake-calls.txt").exists());
        // Race: a new same-named custom record makes the old preview stale.
        std::fs::write(&path, r#"{"mcpServers":{"ted":{"command":"custom"}}}"#).unwrap();
        assert!(
            apply_env(
                &env,
                t.path(),
                ApplyRequest {
                    preview_id: before.preview_id,
                    confirmed: true
                }
            )
            .await
            .is_err()
        );
        assert!(!env.home.join("fake-calls.txt").exists());
        std::fs::write(&path, original).unwrap();
        let p = preview_env(&env).unwrap();
        let held = crate::file_lock::FileLock::try_acquire(&t.path().join("claude-mcp-setup.lock"))
            .unwrap()
            .unwrap();
        assert!(
            apply_env(
                &env,
                t.path(),
                ApplyRequest {
                    preview_id: p.preview_id.clone(),
                    confirmed: true
                },
            )
            .await
            .is_err()
        );
        assert!(!env.home.join("fake-calls.txt").exists());
        drop(held);
        let result = apply_env(
            &env,
            t.path(),
            ApplyRequest {
                preview_id: p.preview_id,
                confirmed: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(result.added, vec!["ted", "radar", "pist"]);
        assert!(result.issues.is_empty());
        assert!(!result.preview.can_apply);
        for name in NAMES {
            assert_eq!(get(&result.preview, name).status, "configured");
        }
        let output = serde_json::to_string(&result).unwrap();
        assert!(!output.contains("NEVER_PRINT"));
        assert!(!output.contains("FAKE_PRIVATE_OUTPUT"));
        let cfg: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let original_json: Value = serde_json::from_str(original).unwrap();
        assert_eq!(
            cfg["mcpServers"]["custom"],
            original_json["mcpServers"]["custom"]
        );
        assert_eq!(cfg["projects"], original_json["projects"]);
        let calls = std::fs::read_to_string(env.home.join("fake-calls.txt")).unwrap();
        assert_eq!(calls.lines().collect::<Vec<_>>(), NAMES);
        let again = apply_env(
            &env,
            t.path(),
            ApplyRequest {
                preview_id: result.preview.preview_id,
                confirmed: true,
            },
        )
        .await
        .unwrap();
        assert!(again.added.is_empty());
        assert!(again.issues.is_empty());
        assert_eq!(
            std::fs::read_to_string(env.home.join("fake-calls.txt")).unwrap(),
            calls
        );
        // A custom existing entry blocks only that name; failed CLI add is not
        // advertised as configured, and another missing row can still succeed.
        std::fs::write(
            &path,
            r#"{"mcpServers":{"ted":{"command":"do-not-overwrite"}}}"#,
        )
        .unwrap();
        std::fs::write(env.home.join("fail-radar"), "fixture").unwrap();
        let p = preview_env(&env).unwrap();
        let partial = apply_env(
            &env,
            t.path(),
            ApplyRequest {
                preview_id: p.preview_id,
                confirmed: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(partial.added, vec!["pist"]);
        assert_eq!(partial.issues.len(), 1);
        assert_eq!(get(&partial.preview, "ted").status, "conflict");
        assert_eq!(get(&partial.preview, "radar").status, "missing");
        assert!(
            !serde_json::to_string(&partial)
                .unwrap()
                .contains("do-not-overwrite")
        );
    }

    #[test]
    fn invalid_or_custom_profile_fails_closed() {
        let t = tempfile::tempdir().unwrap();
        let mut env = fixture(t.path(), false);
        let path = env.home.join(".claude.json");
        std::fs::write(&path, "invalid secret text").unwrap();
        assert!(preview_env(&env).is_err());
        env.blocker = Some("Custom profile blocked".into());
        let p = preview_env(&env).unwrap();
        assert!(!p.can_apply);
        assert!(p.rows.iter().all(|r| r.status == "unavailable"));
    }
}
