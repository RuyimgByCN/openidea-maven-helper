use openidea_plugin::{Appearance, host};
use serde::{Deserialize, Serialize};

const STORAGE_UI_STATE: &str = "analyzer_ui_state";
const STORAGE_CUSTOM_GOALS: &str = "custom_goals_override";

pub const DARK_CONFLICT_COLOR: &str = "#E5534B";
pub const DARK_SEARCH_BG_COLOR: &str = "#3B5B2A";
pub const LIGHT_CONFLICT_COLOR: &str = "#CF222E";
pub const LIGHT_SEARCH_BG_COLOR: &str = "#D4EDBC";

pub fn default_colors_for_appearance(appearance: Appearance) -> (&'static str, &'static str) {
    match appearance {
        Appearance::Light => (LIGHT_CONFLICT_COLOR, LIGHT_SEARCH_BG_COLOR),
        Appearance::Dark => (DARK_CONFLICT_COLOR, DARK_SEARCH_BG_COLOR),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalEntry {
    pub command_line: String,
    #[serde(default)]
    pub name: String,
}

impl GoalEntry {
    pub fn display_label(&self) -> &str {
        if self.name.trim().is_empty() {
            self.command_line.trim()
        } else {
            self.name.trim()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasEntry {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ListSortMode {
    ArtifactId,
    GroupId,
    Size,
}

impl Default for ListSortMode {
    fn default() -> Self {
        Self::ArtifactId
    }
}

impl ListSortMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "groupid" | "group_id" | "group" => Self::GroupId,
            "size" => Self::Size,
            _ => Self::ArtifactId,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnalyzerViewMode {
    Conflicts,
    List,
    Tree,
}

impl Default for AnalyzerViewMode {
    fn default() -> Self {
        Self::Conflicts
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzerUiState {
    #[serde(default)]
    pub view_mode: AnalyzerViewMode,
    #[serde(default)]
    pub show_group_id: bool,
    #[serde(default)]
    pub show_size: bool,
    #[serde(default)]
    pub filter_tree: bool,
    #[serde(default)]
    pub hide_tests: bool,
    #[serde(default)]
    pub search: String,
    #[serde(default)]
    pub search_history: Vec<String>,
}

impl Default for AnalyzerUiState {
    fn default() -> Self {
        Self {
            view_mode: AnalyzerViewMode::Conflicts,
            show_group_id: false,
            show_size: false,
            filter_tree: false,
            hide_tests: false,
            search: String::new(),
            search_history: Vec::new(),
        }
    }
}

impl AnalyzerUiState {
    pub fn load() -> Self {
        host::storage::get(STORAGE_UI_STATE)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string(self) {
            let _ = host::storage::set(STORAGE_UI_STATE, &json);
        }
    }

    pub fn push_search_history(&mut self, query: &str) {
        let q = query.trim();
        if q.is_empty() {
            return;
        }
        self.search_history
            .retain(|item| !item.eq_ignore_ascii_case(q));
        self.search_history.insert(0, q.to_owned());
        self.search_history.truncate(20);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub language: String,
    pub run_in_terminal: bool,
    pub terminal_command: String,
    pub enable_delete_key: bool,
    pub list_sort_mode: ListSortMode,
    pub agent_provider: String,
    pub conflict_color: String,
    pub search_background_color: String,
    pub goals: Vec<GoalEntry>,
    pub plugin_aware_goals: Vec<GoalEntry>,
    pub aliases: Vec<AliasEntry>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: "auto".into(),
            run_in_terminal: false,
            terminal_command: "mvn".into(),
            enable_delete_key: true,
            list_sort_mode: ListSortMode::ArtifactId,
            agent_provider: "claude".into(),
            conflict_color: DARK_CONFLICT_COLOR.into(),
            search_background_color: DARK_SEARCH_BG_COLOR.into(),
            goals: default_goals(),
            plugin_aware_goals: default_plugin_aware_goals(),
            aliases: Vec::new(),
        }
    }
}

pub fn default_goals() -> Vec<GoalEntry> {
    [
        ("clean install", "clean install"),
        (
            "clean install -Dmaven.test.skip=true",
            "clean install (skip tests)",
        ),
        ("clean compile", "clean compile"),
        ("clean test", "clean test"),
        ("clean package", "clean package"),
        ("test-compile", "test-compile"),
        ("clean", "clean"),
        ("compile", "compile"),
        ("test", "test"),
        ("package", "package"),
        ("install", "install"),
        ("deploy", "deploy"),
        ("dependency:tree", "dependency:tree"),
    ]
    .into_iter()
    .map(|(cmd, name)| GoalEntry {
        command_line: cmd.into(),
        name: name.into(),
    })
    .collect()
}

pub fn default_plugin_aware_goals() -> Vec<GoalEntry> {
    [
        ("jetty:run", "jetty:run"),
        ("spring-boot:run", "spring-boot:run"),
        ("tomcat7:run", "tomcat7:run"),
        ("exec:java", "exec:java"),
    ]
    .into_iter()
    .map(|(cmd, name)| GoalEntry {
        command_line: cmd.into(),
        name: name.into(),
    })
    .collect()
}

fn load_setting_json<T: serde::de::DeserializeOwned>(key: &str) -> Option<T> {
    host::setting(key).and_then(|raw| serde_json::from_str(&raw).ok())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredGoals {
    settings_raw: String,
    goals: Vec<GoalEntry>,
}

pub fn normalize_terminal_command(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("mvnd") {
        "mvnd"
    } else {
        "mvn"
    }
}

impl Settings {
    pub fn load() -> Self {
        let mut s = Self::default();
        let (default_conflict, default_search_bg) =
            default_colors_for_appearance(host::appearance());
        s.conflict_color = default_conflict.into();
        s.search_background_color = default_search_bg.into();
        if let Some(v) = host::setting_string("language") {
            s.language = v;
        }
        if let Some(v) = host::setting_bool("runInTerminal") {
            s.run_in_terminal = v;
        }
        if let Some(v) = host::setting_string("terminalCommand") {
            s.terminal_command = normalize_terminal_command(&v).to_owned();
        }
        if let Some(v) = host::setting_bool("enableDeleteKey") {
            s.enable_delete_key = v;
        }
        if let Some(v) = host::setting_string("listSortMode") {
            s.list_sort_mode = ListSortMode::parse(&v);
        }
        if let Some(v) = host::setting_string("agentProvider") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                s.agent_provider = trimmed.to_owned();
            }
        }
        if let Some(v) = host::setting_string("conflictColor") {
            if v.starts_with('#') && v.len() == 7 {
                s.conflict_color = v;
            }
        }
        if let Some(v) = host::setting_string("searchBackgroundColor") {
            if v.starts_with('#') && v.len() == 7 {
                s.search_background_color = v;
            }
        }
        let settings_raw = host::setting("goals").unwrap_or_default();
        let settings_goals = serde_json::from_str::<Vec<GoalEntry>>(&settings_raw)
            .ok()
            .filter(|g| !g.is_empty());
        if let Some(stored) = load_stored_goals(&settings_raw) {
            s.goals = stored;
        } else if let Some(goals) = settings_goals {
            s.goals = goals;
        }
        if let Some(pg) = load_setting_json::<Vec<GoalEntry>>("pluginAwareGoals") {
            s.plugin_aware_goals = pg;
        }
        if let Some(aliases) = load_setting_json::<Vec<AliasEntry>>("aliases") {
            s.aliases = aliases;
        }
        s
    }
}

pub fn load_stored_goals(current_settings_raw: &str) -> Option<Vec<GoalEntry>> {
    let raw = host::storage::get(STORAGE_CUSTOM_GOALS).ok().flatten()?;
    if let Ok(stored) = serde_json::from_str::<StoredGoals>(&raw) {
        if stored.settings_raw == current_settings_raw {
            return Some(stored.goals);
        }
        // User edited goals in OpenIDEA Settings since last popup edit -> drop stale override.
        let _ = host::storage::delete(STORAGE_CUSTOM_GOALS);
        return None;
    }
    None
}

pub fn save_stored_goals(goals: &[GoalEntry]) {
    let stored = StoredGoals {
        settings_raw: host::setting("goals").unwrap_or_default(),
        goals: goals.to_vec(),
    };
    if let Ok(raw) = serde_json::to_string(&stored) {
        let _ = host::storage::set(STORAGE_CUSTOM_GOALS, &raw);
    }
}
