pub mod analyzer;
pub mod goals;
pub mod i18n;
pub mod modules;
pub mod pom_xml;
pub mod settings;

use analyzer::{AnalyzerSnapshot, build_snapshot_with_budget, has_call_budget, prepare_nodes};
use goals::{
    MacroContext, PluginGoalView, TestTarget, build_macro_context, build_test_file_goals,
    expand_command_line, extract_test_target, inspect_test_config, matching_plugin_goals,
    tokenize_args,
};
use modules::{
    format_module_title, norm_path, resolve_current_module, resolve_root_module, to_project_rel,
};
use openidea_plugin::views::{TabBadge, TabPlacement, View, ViewEvent, Viewport, Views, WebTab};
use openidea_plugin::{
    Context, Error, Event, EventKind, Invocation, MavenDependencyNode, MavenPluginInfo,
    MavenProjectInfo, MavenRunRequest, NewTask, NotificationLevel, Plugin, Position,
    ProblemsChangedPaths, Project, Range, RunAnything, RunAnythingItem, TextEdit, host,
    register_plugin,
};
use pom_xml::{
    TestPluginConfig, build_exclude_edit, build_remove_dependency_edit, find_dependency_location,
    find_parent_relative_path, merge_test_plugin_configs, range_to_utf16_offsets,
};
use serde::Deserialize;
use serde_json::{Value, json};
use settings::{AnalyzerUiState, AnalyzerViewMode, GoalEntry, Settings, save_stored_goals};
use std::collections::{BTreeSet, HashMap};

pub const VIEW_ANALYZER: &str = "dependency-analyzer";
pub const VIEW_ANALYZER_TAB: &str = "dependency-analyzer-tab";
pub const VIEW_QUICK_RUN: &str = "quick-run";
pub const VIEW_QUICK_RUN_ROOT: &str = "quick-run-root";

#[derive(Clone, Debug)]
struct TabContext {
    pom_path: String,
    selected_key: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct PendingQuickRun {
    is_root: bool,
    module_pom: Option<String>,
    runner_pom: Option<String>,
    module_dir: Option<String>,
    module_title: String,
    module_version: String,
    all_module_names: String,
    plugins: Vec<MavenPluginInfo>,
    test_target: Option<TestTarget>,
}

#[derive(Default)]
pub struct MavenHelperPlugin {
    settings: Settings,
    ui_state: AnalyzerUiState,
    tabs: HashMap<String, TabContext>,
    open_web_tabs: HashMap<String, String>,
    stale_poms: BTreeSet<String>,
    cached_projects: HashMap<String, Vec<MavenProjectInfo>>,
    pending_quick_run: HashMap<String, PendingQuickRun>,
    transient_view_states: HashMap<String, Value>,
    /// Last `isPom` value written to storage, so a value already stored isn't rewritten.
    is_pom: Option<bool>,
    /// Detached task handle for an in-flight Maven reimport (survives across calls until
    /// `build-synced` or `task-cancelled`).
    reimport_task: Option<host::Task>,
    reimport_cancelled: bool,
}

/// Storage key of the last `isPom` value.
const STORAGE_IS_POM: &str = "is_pom_editor";
const REIMPORT_TASK_ID: &str = "maven-helper:reimport";
const MIN_REIMPORT_BUDGET_MS: u32 = 200;
const MIN_DEPENDENCY_FETCH_BUDGET_MS: u32 = 150;
const MIN_EAGER_BADGE_BUDGET_MS: u32 = 1_000;

impl MavenHelperPlugin {
    fn refresh_settings(&mut self) {
        self.settings = Settings::load();
    }

    /// Publishes `plugin.ruyimg.maven-helper.isPom` (drives the editor.title quick actions).
    /// Always publishes: the host scopes the key to the invoking window (global from `activate`),
    /// so one window's value says nothing about another's; the host skips an unchanged write.
    fn set_is_pom(&mut self, is_pom: bool) {
        let _ = host::set_context("isPom", is_pom);
        if self.is_pom != Some(is_pom) {
            self.is_pom = Some(is_pom);
            let _ = host::storage::set(STORAGE_IS_POM, if is_pom { "1" } else { "0" });
        }
    }

    /// Re-derives `isPom` from the window's focused editor, for calls that carry one (a reload
    /// clears the key and no focus event follows when the pom editor is already focused).
    fn sync_is_pom(&mut self, ctx: &Invocation) {
        if let Some(editor) = ctx.editor() {
            self.set_is_pom(is_pom_file_path(&editor.path()));
        }
    }

    fn is_zh(&self) -> bool {
        i18n::is_zh(&self.settings.language, &host::locale())
    }

    fn load_projects(&mut self, project: &Project) -> Vec<MavenProjectInfo> {
        let projects = project.maven_projects().unwrap_or_default();
        if let Ok(root) = project.root() {
            self.cached_projects
                .insert(norm_path(&root), projects.clone());
        }
        projects
    }

    fn read_pom_text(&self, pom_path: &str, ctx: Option<&Invocation>) -> Option<String> {
        if let Some(inv) = ctx {
            let root = inv.project().and_then(|p| p.root().ok());
            let wanted_rel = to_project_rel(pom_path, root.as_deref());
            if let Some(editor) = inv.editor()
                && to_project_rel(&editor.path(), root.as_deref()) == wanted_rel
                && let Ok(doc) = editor.document()
            {
                return Some(doc.text);
            }
            if let Some(proj) = inv.project() {
                if let Ok(text) = proj.read_file(&wanted_rel) {
                    return Some(text);
                }
                if let Some(ref r) = root {
                    let abs = format!("{}/{}", norm_path(r), wanted_rel);
                    if let Ok(text) = proj.read_file(&abs) {
                        return Some(text);
                    }
                }
            }
        }
        None
    }

    fn inspect_test_config_chain(&self, start_pom_rel: &str, ctx: &Invocation) -> TestPluginConfig {
        let mut configs = Vec::new();
        let mut cur = Some(norm_path(start_pom_rel));
        let mut visited = BTreeSet::new();
        for _ in 0..4 {
            let Some(pom_rel) = cur else { break };
            if !visited.insert(pom_rel.clone()) {
                break;
            }
            let Some(xml) = self.read_pom_text(&pom_rel, Some(ctx)) else {
                break;
            };
            configs.push(inspect_test_config(Some(&xml)));
            cur = find_parent_relative_path(&xml).map(|rel| resolve_relative_pom(&pom_rel, &rel));
        }
        merge_test_plugin_configs(&configs)
    }

    fn find_dep_in_pom_chain(
        &self,
        start_pom_rel: &str,
        group: &str,
        artifact: &str,
        target_group: &str,
        target_artifact: &str,
        live_xml: Option<&str>,
        ctx: &Invocation,
    ) -> Option<(String, Position)> {
        let mut cur = Some(norm_path(start_pom_rel));
        let mut visited = BTreeSet::new();
        let mut fallback: Option<(String, Position)> = None;
        for step in 0..4 {
            let Some(pom_rel) = cur else { break };
            if !visited.insert(pom_rel.clone()) {
                break;
            }
            let xml = if step == 0 && live_xml.is_some_and(|s| !s.trim().is_empty()) {
                live_xml.map(str::to_owned)
            } else {
                self.read_pom_text(&pom_rel, Some(ctx))
            };
            let Some(xml) = xml else { break };
            if let Some(pos) = find_dependency_location(&xml, group, artifact) {
                return Some((pom_rel, pos));
            }
            if fallback.is_none()
                && let Some(pos) = find_dependency_location(&xml, target_group, target_artifact)
            {
                fallback = Some((pom_rel.clone(), pos));
            }
            cur = find_parent_relative_path(&xml).map(|rel| resolve_relative_pom(&pom_rel, &rel));
        }
        fallback
    }

    fn reload_maven_with_task(&mut self) -> Result<(), Error> {
        if !has_call_budget(host::call_budget(), MIN_REIMPORT_BUDGET_MS) {
            let msg = if self.is_zh() {
                "当前调用时间预算不足，已跳过 Maven 重新导入，请稍后重试。"
            } else {
                "Insufficient call budget remaining for Maven reimport; please retry."
            };
            host::notify(NotificationLevel::Warning, "Maven Helper", msg);
            return Err(Error::Failed(msg.into()));
        }
        let title = if self.is_zh() {
            "正在重新导入 Maven 项目…"
        } else {
            "Reloading Maven projects..."
        };
        self.reimport_cancelled = false;
        self.reimport_task = None;

        match host::begin_detached_task(REIMPORT_TASK_ID, title) {
            Ok(task) => {
                task.report(0, None, Some(title));
                self.reimport_task = Some(task);
                let res = host::reload_maven();
                if res.is_err()
                    || self
                        .reimport_task
                        .as_ref()
                        .is_some_and(host::Task::is_cancelled)
                {
                    self.reimport_task = None;
                }
                res
            }
            Err(_) => {
                let _task = host::begin_task(title, true);
                host::reload_maven()
            }
        }
    }

    fn refresh_all_open_analyzers(&mut self, ctx: &Invocation) {
        let mut pairs: Vec<(String, String)> = self
            .tabs
            .iter()
            .map(|(id, tc)| (id.clone(), tc.pom_path.clone()))
            .collect();
        for (key, pom) in &self.open_web_tabs {
            let np = norm_path(pom);
            if !pairs.iter().any(|(_, existing)| norm_path(existing) == np) {
                pairs.push((key.clone(), pom.clone()));
            }
        }
        for (tab_id, pom_path) in pairs {
            if !has_call_budget(host::call_budget(), MIN_DEPENDENCY_FETCH_BUDGET_MS) {
                break;
            }
            self.push_analyzer_snapshot(&tab_id, &pom_path, ctx);
        }
    }

    fn refresh_analyzers_for_poms(&mut self, pom_rels: &[String], ctx: &Invocation) {
        let wanted: BTreeSet<String> = pom_rels.iter().map(|p| norm_path(p)).collect();
        if wanted.is_empty() {
            return;
        }
        let mut pairs: Vec<(String, String)> = self
            .tabs
            .iter()
            .filter(|(_, tc)| wanted.contains(&norm_path(&tc.pom_path)))
            .map(|(id, tc)| (id.clone(), tc.pom_path.clone()))
            .collect();
        for (key, pom) in &self.open_web_tabs {
            let np = norm_path(pom);
            if wanted.contains(&np)
                && !pairs.iter().any(|(_, existing)| norm_path(existing) == np)
            {
                pairs.push((key.clone(), pom.clone()));
            }
        }
        for (tab_id, pom_path) in pairs {
            if !has_call_budget(host::call_budget(), MIN_DEPENDENCY_FETCH_BUDGET_MS) {
                break;
            }
            self.push_analyzer_snapshot(&tab_id, &pom_path, ctx);
        }
    }

    fn build_analyzer_snapshot(
        &mut self,
        tab_id: &str,
        pom_path: &str,
        ctx: &Invocation,
    ) -> AnalyzerSnapshot {
        self.refresh_settings();
        let proj = ctx
            .project()
            .or_else(|| host::projects().ok().and_then(|mut ps| ps.drain(..).next()));
        let root = proj.as_ref().and_then(|p| p.root().ok());
        let pom_rel = to_project_rel(pom_path, root.as_deref());
        let pom_abs = if pom_path.starts_with('/')
            || pom_path.as_bytes().get(1).is_some_and(|b| *b == b':')
        {
            norm_path(pom_path)
        } else if let Some(ref r) = root {
            format!("{}/{}", r.trim_end_matches(&['/', '\\']), pom_rel)
        } else {
            pom_rel.clone()
        };

        let projects = proj
            .as_ref()
            .map(|p| self.load_projects(p))
            .unwrap_or_default();
        let mut module = projects.iter().find(|m| {
            to_project_rel(&m.pom, root.as_deref()) == pom_rel
                || (!pom_abs.is_empty() && norm_path(&m.pom) == pom_abs)
        });

        let mut synced_deps: Vec<MavenDependencyNode> = Vec::new();
        if let Some(ref p) = proj {
            let mut candidates: Vec<&str> = Vec::with_capacity(3);
            if !pom_abs.is_empty() && pom_abs != pom_rel {
                candidates.push(pom_abs.as_str());
            }
            if !pom_rel.is_empty() && !candidates.contains(&pom_rel.as_str()) {
                candidates.push(pom_rel.as_str());
            }
            if let Some(m) = module
                && !m.pom.is_empty()
                && !candidates.contains(&m.pom.as_str())
            {
                candidates.push(m.pom.as_str());
            }
            for cand in candidates {
                if !has_call_budget(host::call_budget(), MIN_DEPENDENCY_FETCH_BUDGET_MS) {
                    break;
                }
                synced_deps = p.maven_dependencies(cand).unwrap_or_default();
                if !synced_deps.is_empty() {
                    break;
                }
            }
        }

        if module.is_none()
            && let Some(root_dep) = synced_deps.first()
        {
            module = projects
                .iter()
                .find(|m| {
                    m.group_id == root_dep.group
                        && m.artifact_id == root_dep.artifact
                        && (root_dep.version.is_empty() || m.version == root_dep.version)
                })
                .or_else(|| {
                    projects.iter().find(|m| {
                        !root_dep.artifact.is_empty()
                            && m.group_id == root_dep.group
                            && m.artifact_id == root_dep.artifact
                    })
                });
        }

        let synced_flag = if let Some(m) = module {
            m.synced && !synced_deps.is_empty()
        } else if !synced_deps.is_empty() {
            projects.iter().any(|m| m.synced)
                || synced_deps
                    .iter()
                    .any(|n| n.size_bytes.is_some() || n.parent.is_some_and(|p| p > 0))
        } else {
            false
        };

        let project_name = module.map(format_module_title).unwrap_or_else(|| {
            let file = pom_file_name(&pom_rel);
            let dir = parent_dir_rel_of(&pom_rel);
            if file.is_empty() || file == "pom.xml" {
                if dir.is_empty() {
                    "pom.xml".to_owned()
                } else {
                    dir
                }
            } else if dir.is_empty() {
                file.to_owned()
            } else {
                format!("{dir}/{file}")
            }
        });

        let pom_xml = if synced_deps.is_empty() {
            self.read_pom_text(&pom_rel, Some(ctx))
        } else {
            None
        };
        let (raw_nodes, effective_synced) =
            prepare_nodes(&synced_deps, pom_xml.as_deref(), synced_flag);

        let unsynced_reason = if effective_synced {
            None
        } else if module.is_some() || !synced_deps.is_empty() {
            Some("notSynced".to_owned())
        } else if pom_file_name(&pom_rel) != "pom.xml" {
            Some("unlinkedAlternatePom".to_owned())
        } else {
            Some("unlinkedPom".to_owned())
        };

        let stale = self.stale_poms.contains(&pom_rel) || module.is_some_and(|m| m.stale);
        let selected = self.tabs.get(tab_id).and_then(|t| t.selected_key.clone());
        let zh = self.is_zh();
        let mut snap = build_snapshot_with_budget(
            tab_id,
            &pom_rel,
            &project_name,
            &raw_nodes,
            effective_synced,
            stale,
            &self.ui_state,
            &self.settings,
            selected.as_deref(),
            i18n::strings(zh),
            Some(host::call_budget()),
        );
        snap.unsynced_reason = unsynced_reason;
        snap
    }

    fn post_analyzer_message_to(&self, web_tab_key: Option<&str>, pom_rel: &str, payload: &str) {
        if let Some(key) = web_tab_key {
            let _ = host::post_tab_message(VIEW_ANALYZER_TAB, key, payload);
        } else {
            let _ = host::post_view_message(VIEW_ANALYZER, payload);
            for (key, tracked_pom) in &self.open_web_tabs {
                if norm_path(tracked_pom) == norm_path(pom_rel) {
                    let _ = host::post_tab_message(VIEW_ANALYZER_TAB, key, payload);
                }
            }
        }
    }

    fn sync_analyzer_tab_badge(&self, key: &str, conflict_count: usize) {
        if conflict_count > 0 {
            let count = if conflict_count > 99 {
                "99+".to_owned()
            } else {
                conflict_count.to_string()
            };
            let tooltip = if self.is_zh() {
                format!("{conflict_count} 个依赖冲突")
            } else {
                format!("{conflict_count} dependency conflict(s)")
            };
            let _ = host::set_web_tab_badge(
                VIEW_ANALYZER_TAB,
                key,
                TabBadge::Danger,
                Some(&count),
                Some(&tooltip),
            );
        } else {
            let _ = host::set_web_tab_badge(VIEW_ANALYZER_TAB, key, TabBadge::None, None, None);
        }
    }

    fn open_analyzer_web_tab_only(&mut self, pom_rel: &str) -> Result<(), Error> {
        let title = format!("Dependencies ({})", pom_file_name(pom_rel));
        let mut wt = WebTab::new(VIEW_ANALYZER_TAB, pom_rel, &title);
        wt.placement = TabPlacement::BesideRight;
        wt.params = Some(json!({ "pomPath": pom_rel }).to_string());
        host::open_web_tab(&wt)?;
        self.open_web_tabs
            .insert(pom_rel.to_owned(), pom_rel.to_owned());
        Ok(())
    }

    fn open_analyzer_web_tab(&mut self, pom_path: &str, ctx: &Invocation) -> Result<(), Error> {
        let root = ctx.project().and_then(|p| p.root().ok());
        let pom_rel = to_project_rel(pom_path, root.as_deref());
        self.open_analyzer_web_tab_only(&pom_rel)?;
        // Only compute the initial badge eagerly when call budget is ample; otherwise let the
        // WebTab's own `ready` handshake build the snapshot and update the badge asynchronously.
        if has_call_budget(host::call_budget(), MIN_EAGER_BADGE_BUDGET_MS) {
            let snap = self.build_analyzer_snapshot(&pom_rel, &pom_rel, ctx);
            self.sync_analyzer_tab_badge(&pom_rel, snap.counts.conflict_count);
        }
        Ok(())
    }

    fn open_dependency_analyzer_with_reveal(
        &mut self,
        pom: &str,
        ctx: &Invocation,
        reveal: impl FnOnce(&str) -> Result<(), Error>,
    ) -> Result<(), Error> {
        host::open_location(pom, 0, 0)?;
        // `dependency-analyzer` is a `[[contributes.customEditors]]` contribution (`layout = "tabs"`).
        // OpenIDEA hosts whose `views.reveal` only checks `views`/`dialogs` return `Error::NotFound`;
        // fall back cleanly to opening the dedicated `dependency-analyzer-tab` WebTab beside the POM.
        match reveal(VIEW_ANALYZER) {
            Ok(()) => Ok(()),
            Err(Error::NotFound(_)) => self.open_analyzer_web_tab(pom, ctx),
            Err(err) => Err(err),
        }
    }

    fn push_analyzer_snapshot(&mut self, tab_id: &str, pom_path: &str, ctx: &Invocation) {
        let snap = self.build_analyzer_snapshot(tab_id, pom_path, ctx);
        let pom_rel = snap.pom_path.clone();
        let payload = json!({
            "op": "snapshot",
            "tabId": tab_id,
            "pomPath": pom_rel,
            "snapshot": snap,
        })
        .to_string();
        let _ = host::post_view_message(VIEW_ANALYZER, &payload);
        for (key, tracked_pom) in &self.open_web_tabs {
            if norm_path(tracked_pom) == norm_path(&pom_rel) {
                let _ = host::post_tab_message(VIEW_ANALYZER_TAB, key, &payload);
                self.sync_analyzer_tab_badge(key, snap.counts.conflict_count);
            }
        }
    }

    fn handle_analyzer_message(
        &mut self,
        msg: AnalyzerMsg,
        web_tab_key: Option<&str>,
        ctx: &Invocation,
    ) -> Result<(), Error> {
        let tab_id = if msg.tab_id.is_empty() {
            "default".to_owned()
        } else {
            msg.tab_id.clone()
        };
        let root = ctx.project().and_then(|p| p.root().ok());
        let raw_pom = if !msg.pom_path.is_empty() {
            msg.pom_path.clone()
        } else if let Some(key) = web_tab_key.filter(|k| !k.is_empty()) {
            key.to_owned()
        } else if let Some(prev) = self.tabs.get(&tab_id) {
            prev.pom_path.clone()
        } else if let Some(matched) =
            self.resolve_pom_from_text(&msg.pom_xml_text, &msg.pom_file_name, ctx)
        {
            matched
        } else {
            self.resolve_pom_for_command(ctx).unwrap_or_default()
        };
        let pom_path = to_project_rel(&raw_pom, root.as_deref());

        if pom_path.is_empty() {
            return Ok(());
        }

        if let Some(key) = web_tab_key.filter(|k| !k.is_empty()) {
            self.open_web_tabs.insert(key.to_owned(), pom_path.clone());
        }
        if msg.op == "ready"
            && self.tabs.len() >= 16
            && !self.tabs.contains_key(&tab_id)
            && let Some(evict) = self.tabs.keys().next().cloned()
        {
            self.tabs.remove(&evict);
        }
        let entry = self
            .tabs
            .entry(tab_id.clone())
            .or_insert_with(|| TabContext {
                pom_path: pom_path.clone(),
                selected_key: None,
            });
        entry.pom_path = pom_path.clone();

        match msg.op.as_str() {
            "ready" | "init" | "refreshUi" => {
                if msg.op == "refreshUi" {
                    self.stale_poms.remove(&norm_path(&pom_path));
                }
                let root_key = root.as_deref().map(norm_path).unwrap_or_default();
                let view_kind = if web_tab_key.is_some() {
                    VIEW_ANALYZER_TAB
                } else {
                    VIEW_ANALYZER
                };
                let cache_key = format!("{root_key}::{view_kind}::{}", norm_path(&pom_path));
                let cached_state = (msg.op == "ready")
                    .then(|| self.transient_view_states.get(&cache_key).cloned())
                    .flatten();
                if let Some(ref state) = cached_state
                    && let Some(sk) = state.get("selectedKey").and_then(Value::as_str)
                    && !sk.is_empty()
                    && let Some(tc) = self.tabs.get_mut(&tab_id)
                {
                    tc.selected_key = Some(sk.to_owned());
                }
                self.push_analyzer_snapshot(&tab_id, &pom_path, ctx);
                if let Some(state) = cached_state {
                    let restore_payload = json!({
                        "op": "restore",
                        "tabId": tab_id,
                        "pomPath": pom_path,
                        "state": state,
                    })
                    .to_string();
                    if let Some(key) = web_tab_key {
                        let _ = host::post_tab_message(VIEW_ANALYZER_TAB, key, &restore_payload);
                    } else {
                        let _ = host::post_view_message(VIEW_ANALYZER, &restore_payload);
                    }
                }
            }
            "state" => {
                if let Some(state) = msg.state.filter(|v| v.is_object())
                    && state.to_string().len() <= 16_384
                {
                    let root_key = root.as_deref().map(norm_path).unwrap_or_default();
                    let view_kind = if web_tab_key.is_some() {
                        VIEW_ANALYZER_TAB
                    } else {
                        VIEW_ANALYZER
                    };
                    let cache_key = format!("{root_key}::{view_kind}::{}", norm_path(&pom_path));
                    if self.transient_view_states.len() >= 64
                        && !self.transient_view_states.contains_key(&cache_key)
                        && let Some(evict) = self.transient_view_states.keys().next().cloned()
                    {
                        self.transient_view_states.remove(&evict);
                    }
                    self.transient_view_states.insert(cache_key, state);
                }
            }
            "setState" => {
                if let Some(vm) = msg.view_mode {
                    self.ui_state.view_mode = vm;
                }
                if let Some(v) = msg.show_group_id {
                    self.ui_state.show_group_id = v;
                }
                if let Some(v) = msg.show_size {
                    self.ui_state.show_size = v;
                }
                if let Some(v) = msg.filter_tree {
                    self.ui_state.filter_tree = v;
                }
                if let Some(v) = msg.hide_tests {
                    self.ui_state.hide_tests = v;
                }
                if let Some(q) = msg.search {
                    if msg.commit_search {
                        self.ui_state.push_search_history(&q);
                    }
                    self.ui_state.search = q;
                }
                self.ui_state.save();
                self.push_analyzer_snapshot(&tab_id, &pom_path, ctx);
            }
            "selectKey" => {
                if let Some(tc) = self.tabs.get_mut(&tab_id) {
                    tc.selected_key = msg.selected_key.clone();
                }
                self.push_analyzer_snapshot(&tab_id, &pom_path, ctx);
            }
            "jumpToSource" => {
                let target_group = msg
                    .root_direct_group
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&msg.group_id);
                let target_artifact = msg
                    .root_direct_artifact
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&msg.artifact_id);
                let live_xml =
                    (!msg.pom_xml_text.trim().is_empty()).then_some(msg.pom_xml_text.as_str());
                let (target_pom, pos) = self
                    .find_dep_in_pom_chain(
                        &pom_path,
                        &msg.group_id,
                        &msg.artifact_id,
                        target_group,
                        target_artifact,
                        live_xml,
                        ctx,
                    )
                    .unwrap_or_else(|| (pom_path.clone(), Position::new(0, 0)));
                host::open_location(&target_pom, pos.line, pos.character)?;
            }
            "exclude" => {
                let root_group = msg
                    .root_direct_group
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        Error::Invalid(
                            "Missing direct parent dependency groupId for Exclude".into(),
                        )
                    })?;
                let root_artifact = msg
                    .root_direct_artifact
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        Error::Invalid(
                            "Missing direct parent dependency artifactId for Exclude".into(),
                        )
                    })?;
                let use_doc_bridge =
                    msg.doc_version.is_some() && !msg.pom_xml_text.trim().is_empty();
                let xml = if use_doc_bridge {
                    msg.pom_xml_text.clone()
                } else {
                    self.read_pom_text(&pom_path, Some(ctx))
                        .ok_or_else(|| Error::NotFound(format!("Could not read {pom_path}")))?
                };
                match build_exclude_edit(
                    &xml,
                    root_group,
                    root_artifact,
                    &msg.group_id,
                    &msg.artifact_id,
                ) {
                    Ok(Some((range, replacement))) => {
                        if let Some(version) = msg.doc_version.filter(|_| use_doc_bridge) {
                            let (from, to) = range_to_utf16_offsets(&xml, range);
                            let payload = json!({
                                "op": "applyDocumentEdit",
                                "tabId": tab_id,
                                "pomPath": pom_path,
                                "version": version,
                                "from": from,
                                "to": to,
                                "insert": replacement,
                            })
                            .to_string();
                            self.post_analyzer_message_to(web_tab_key, &pom_path, &payload);
                        } else {
                            self.apply_pom_edit(&pom_path, range, replacement, ctx)?;
                            self.stale_poms.insert(norm_path(&pom_path));
                            self.push_analyzer_snapshot(&tab_id, &pom_path, ctx);
                        }
                    }
                    Ok(None) => {
                        host::notify(
                            NotificationLevel::Info,
                            "Maven Helper",
                            &format!("{}:{} is already excluded.", msg.group_id, msg.artifact_id),
                        );
                    }
                    Err(e) => {
                        host::notify(NotificationLevel::Warning, "Maven Helper", &e);
                    }
                }
            }
            "removeDependency" => {
                let use_doc_bridge =
                    msg.doc_version.is_some() && !msg.pom_xml_text.trim().is_empty();
                let xml = if use_doc_bridge {
                    msg.pom_xml_text.clone()
                } else {
                    self.read_pom_text(&pom_path, Some(ctx))
                        .ok_or_else(|| Error::NotFound(format!("Could not read {pom_path}")))?
                };
                match build_remove_dependency_edit(&xml, &msg.group_id, &msg.artifact_id) {
                    Ok(Some((range, replacement))) => {
                        if let Some(version) = msg.doc_version.filter(|_| use_doc_bridge) {
                            let (from, to) = range_to_utf16_offsets(&xml, range);
                            let payload = json!({
                                "op": "applyDocumentEdit",
                                "tabId": tab_id,
                                "pomPath": pom_path,
                                "version": version,
                                "from": from,
                                "to": to,
                                "insert": replacement,
                            })
                            .to_string();
                            self.post_analyzer_message_to(web_tab_key, &pom_path, &payload);
                        } else {
                            self.apply_pom_edit(&pom_path, range, replacement, ctx)?;
                            self.stale_poms.insert(norm_path(&pom_path));
                            self.push_analyzer_snapshot(&tab_id, &pom_path, ctx);
                        }
                    }
                    Ok(None) => {
                        host::notify(
                            NotificationLevel::Info,
                            "Maven Helper",
                            &format!(
                                "Direct dependency {}:{} was not found in {}",
                                msg.group_id, msg.artifact_id, pom_path
                            ),
                        );
                    }
                    Err(e) => {
                        host::notify(NotificationLevel::Warning, "Maven Helper", &e);
                    }
                }
            }
            "copyCoordinates" => {
                let text = if msg.version.is_empty() {
                    format!("{}:{}", msg.group_id, msg.artifact_id)
                } else {
                    format!("{}:{}:{}", msg.group_id, msg.artifact_id, msg.version)
                };
                host::copy_to_clipboard(&text)?;
            }
            "reimport" => {
                self.reload_maven_with_task()?;
                self.stale_poms.clear();
                self.refresh_all_open_analyzers(ctx);
            }
            "openInTab" => {
                self.open_analyzer_web_tab(&pom_path, ctx)?;
            }
            "askAgentResolveConflict" => {
                let snap = self.build_analyzer_snapshot(&tab_id, &pom_path, ctx);
                let target =
                    if !msg.group_id.trim().is_empty() && !msg.artifact_id.trim().is_empty() {
                        format!(
                            "{}:{}{}",
                            msg.group_id.trim(),
                            msg.artifact_id.trim(),
                            if msg.version.trim().is_empty() {
                                String::new()
                            } else {
                                format!(":{}", msg.version.trim())
                            }
                        )
                    } else {
                        "all detected version conflicts".to_owned()
                    };
                let prompt = format!(
                    "Help resolve Maven dependency conflict for `{target}` in `{pom_path}` (conflict count: {}). Recommend safe `<dependencyManagement>` pins or `<exclusions>` without breaking transitive binary compatibility.",
                    snap.counts.conflict_count
                );
                let mut candidates: Vec<&str> = Vec::new();
                let configured = self.settings.agent_provider.trim();
                if !configured.is_empty() {
                    candidates.push(configured);
                }
                for fallback in ["claude", "codex", "gemini", "opencode"] {
                    if !candidates.contains(&fallback) {
                        candidates.push(fallback);
                    }
                }
                let zh = self.is_zh();
                let mut started = false;
                let mut denied = false;
                let mut last_err: Option<String> = None;
                for candidate in candidates {
                    let task = NewTask {
                        provider: candidate.to_owned(),
                        prompt: prompt.clone(),
                        fork: None,
                    };
                    match host::start_agent_task(&task) {
                        Ok(_) => {
                            started = true;
                            break;
                        }
                        Err(Error::Denied(_)) => {
                            denied = true;
                            let _ = host::copy_to_clipboard(&prompt);
                            let body = if zh {
                                "请先在插件权限中启用「agents」权限以直接拉起 Agent（已将提示词复制到剪贴板）。"
                            } else {
                                "Enable the optional 'agents' permission for Maven Helper to start an Agent task directly (prompt copied to clipboard)."
                            };
                            host::notify(NotificationLevel::Warning, "Maven Helper", body);
                            let _ = host::open_permissions();
                            break;
                        }
                        Err(Error::Invalid(reason)) => {
                            last_err = Some(reason);
                        }
                        Err(other) => {
                            last_err = Some(format!("{other:?}"));
                            break;
                        }
                    }
                }
                if !started && !denied {
                    let _ = host::copy_to_clipboard(&prompt);
                    let detail = last_err.unwrap_or_else(|| "unavailable".to_owned());
                    let body = if zh {
                        format!("未能启动 Agent（{detail}），已将冲突解决提示词复制到剪贴板。")
                    } else {
                        format!(
                            "Could not start Agent ({detail}); copied conflict resolution prompt to clipboard."
                        )
                    };
                    host::notify(NotificationLevel::Warning, "Maven Helper", &body);
                }
            }
            "openSettings" => {
                host::open_settings(None)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn resolve_pom_for_command(&mut self, ctx: &Invocation) -> Option<String> {
        let proj = ctx.project();
        let root = proj.as_ref().and_then(|p| p.root().ok());
        if let Some(editor) = ctx.editor() {
            let rel = to_project_rel(&editor.path(), root.as_deref());
            if is_pom_file_path(&rel) {
                return Some(rel);
            }
        }
        let selected = ctx.selected_paths();
        for sp in &selected {
            let rel = to_project_rel(sp, root.as_deref());
            if is_pom_file_path(&rel) {
                return Some(rel);
            }
        }
        let proj = proj?;
        let projects = self.load_projects(&proj);
        let editor_path = ctx.editor().map(|e| e.path());
        if let Some(m) = resolve_current_module(
            &projects,
            &selected,
            editor_path.as_deref(),
            root.as_deref(),
        ) {
            return Some(to_project_rel(&m.pom, root.as_deref()));
        }
        if proj.exists("pom.xml").unwrap_or(false) {
            return Some("pom.xml".to_owned());
        }
        None
    }

    fn resolve_pom_from_text(
        &mut self,
        pom_xml_text: &str,
        pom_file_name: &str,
        ctx: &Invocation,
    ) -> Option<String> {
        let trimmed = pom_xml_text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let proj = ctx.project()?;
        let root_path = proj.root().ok();
        let wanted_name = pom_file_name.trim();
        if let Some(editor) = ctx.editor() {
            let rel = to_project_rel(&editor.path(), root_path.as_deref());
            if is_pom_file_path(&rel)
                && (wanted_name.is_empty() || crate::pom_file_name(&rel) == wanted_name)
                && editor
                    .document()
                    .ok()
                    .is_some_and(|d| d.text.trim() == trimmed)
            {
                return Some(rel);
            }
        }
        let projects = self.load_projects(&proj);
        if !wanted_name.is_empty() && wanted_name != "pom.xml" {
            if self
                .read_pom_text(wanted_name, Some(ctx))
                .is_some_and(|c| c.trim() == trimmed)
            {
                return Some(wanted_name.to_owned());
            }
            for m in &projects {
                if !has_call_budget(host::call_budget(), MIN_DEPENDENCY_FETCH_BUDGET_MS) {
                    break;
                }
                let dir = to_project_rel(&m.dir, root_path.as_deref());
                let cand = if dir.is_empty() {
                    wanted_name.to_owned()
                } else {
                    format!("{}/{wanted_name}", dir.trim_end_matches('/'))
                };
                if self
                    .read_pom_text(&cand, Some(ctx))
                    .is_some_and(|c| c.trim() == trimmed)
                {
                    return Some(cand);
                }
            }
        }
        // 1. Exact file content match across linked Maven POMs
        for m in &projects {
            if !has_call_budget(host::call_budget(), MIN_DEPENDENCY_FETCH_BUDGET_MS) {
                break;
            }
            let rel = to_project_rel(&m.pom, root_path.as_deref());
            if !wanted_name.is_empty() && crate::pom_file_name(&rel) != wanted_name {
                continue;
            }
            if self
                .read_pom_text(&rel, Some(ctx))
                .or_else(|| proj.read_file(&m.pom).ok())
                .is_some_and(|content| content.trim() == trimmed)
            {
                return Some(rel);
            }
        }
        // 2. Artifact/group coordinate match from parsed XML root (standard pom.xml only)
        if wanted_name.is_empty() || wanted_name == "pom.xml" {
            let static_nodes = pom_xml::parse_static_dependencies(pom_xml_text);
            if let Some(root) = static_nodes.first()
                && let Some(m) = projects.iter().find(|m| {
                    !root.artifact.is_empty()
                        && m.artifact_id == root.artifact
                        && (root.group.is_empty() || m.group_id == root.group)
                })
            {
                return Some(to_project_rel(&m.pom, root_path.as_deref()));
            }
        }
        None
    }

    fn capture_quick_run_context(
        &mut self,
        view_id: &str,
        is_root: bool,
        ctx: &Invocation,
    ) -> PendingQuickRun {
        self.refresh_settings();
        let proj = ctx.project();
        let root = proj.as_ref().and_then(|p| p.root().ok());
        let projects = proj
            .as_ref()
            .map(|p| self.load_projects(p))
            .unwrap_or_default();
        let selected = ctx.selected_paths();
        let editor = ctx.editor();
        let editor_path = editor.as_ref().map(|e| e.path());

        let current = resolve_current_module(
            &projects,
            &selected,
            editor_path.as_deref(),
            root.as_deref(),
        );
        let target_module = if is_root {
            resolve_root_module(&projects, current, root.as_deref())
        } else {
            current
        };

        let test_target = editor.as_ref().and_then(|ed| {
            let path = ed.path();
            let doc = ed.document().ok()?;
            let caret_line = ed
                .selections()
                .ok()
                .and_then(|s| s.first().map(|r| r.end.line))
                .unwrap_or(0);
            extract_test_target(&path, &doc.text, caret_line)
        });

        let explicit_pom = if !is_root {
            editor_path
                .as_deref()
                .map(|p| to_project_rel(p, root.as_deref()))
                .filter(|rel| is_pom_file_path(rel))
                .or_else(|| {
                    selected
                        .iter()
                        .map(|sp| to_project_rel(sp, root.as_deref()))
                        .find(|rel| is_pom_file_path(rel))
                })
        } else {
            None
        };

        let (
            module_pom,
            runner_pom,
            module_dir,
            module_title,
            module_version,
            plugins,
            macro_module,
        ) = if let Some(ep) = explicit_pom {
            if let Some(m) = projects
                .iter()
                .find(|m| to_project_rel(&m.pom, root.as_deref()) == ep)
            {
                (
                    Some(ep.clone()),
                    Some(ep),
                    Some(to_project_rel(&m.dir, root.as_deref())),
                    format_module_title(m),
                    m.version.clone(),
                    m.plugins.clone(),
                    Some(m),
                )
            } else {
                let ep_dir = parent_dir_rel_of(&ep);
                let same_dir_mod = projects
                    .iter()
                    .find(|m| to_project_rel(&m.dir, root.as_deref()) == ep_dir);
                let title = if let Some(m) = same_dir_mod {
                    format!("{} ({})", format_module_title(m), pom_file_name(&ep))
                } else {
                    pom_file_name(&ep).to_owned()
                };
                (
                    Some(ep.clone()),
                    same_dir_mod.map(|m| to_project_rel(&m.pom, root.as_deref())),
                    Some(ep_dir),
                    title,
                    same_dir_mod.map(|m| m.version.clone()).unwrap_or_default(),
                    same_dir_mod.map(|m| m.plugins.clone()).unwrap_or_default(),
                    same_dir_mod,
                )
            }
        } else {
            let (pom, runner_pom, dir, title, version, plugins) = match target_module {
                Some(m) => {
                    let p = to_project_rel(&m.pom, root.as_deref());
                    (
                        Some(p.clone()),
                        Some(p),
                        Some(to_project_rel(&m.dir, root.as_deref())),
                        format_module_title(m),
                        m.version.clone(),
                        m.plugins.clone(),
                    )
                }
                None => {
                    let pom = proj
                        .as_ref()
                        .filter(|p| p.exists("pom.xml").unwrap_or(false))
                        .map(|_| "pom.xml".to_owned());
                    let title = root
                        .as_deref()
                        .and_then(|r| r.trim_end_matches('/').rsplit('/').next())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Maven Project")
                        .to_owned();
                    (
                        pom,
                        None,
                        Some(String::new()),
                        title,
                        String::new(),
                        Vec::new(),
                    )
                }
            };
            (pom, runner_pom, dir, title, version, plugins, target_module)
        };

        let all_module_names = macro_module
            .map(|m| build_macro_context(m, &projects, test_target.as_ref()).1)
            .unwrap_or_else(|| module_title.clone());

        let info = PendingQuickRun {
            is_root,
            module_pom,
            runner_pom,
            module_dir,
            module_title,
            module_version,
            all_module_names,
            plugins,
            test_target,
        };
        self.pending_quick_run
            .insert(view_id.to_owned(), info.clone());
        info
    }

    fn build_quick_run_payload(&mut self, view_id: &str, ctx: &Invocation) -> Value {
        let is_root = view_id == VIEW_QUICK_RUN_ROOT;
        let info = self
            .pending_quick_run
            .get(view_id)
            .cloned()
            .unwrap_or_else(|| self.capture_quick_run_context(view_id, is_root, ctx));
        let zh = self.is_zh();
        let plugin_goals: Vec<PluginGoalView> =
            matching_plugin_goals(&info.plugins, &self.settings.plugin_aware_goals);

        json!({
            "op": "init",
            "viewId": view_id,
            "isRoot": info.is_root,
            "modulePom": info.module_pom,
            "hasLinkedModel": info.runner_pom.is_some(),
            "moduleDir": info.module_dir,
            "moduleTitle": info.module_title,
            "moduleVersion": info.module_version,
            "allModuleNames": info.all_module_names,
            "runInTerminal": self.settings.run_in_terminal,
            "terminalCommand": self.settings.terminal_command,
            "enableDeleteKey": self.settings.enable_delete_key,
            "goals": self.settings.goals,
            "pluginGoals": plugin_goals,
            "plugins": info.plugins.iter().map(|p| json!({
                "groupId": p.group_id,
                "artifactId": p.artifact_id,
                "version": p.version,
                "prefix": p.prefix,
                "goals": p.goals,
            })).collect::<Vec<_>>(),
            "aliases": self.settings.aliases,
            "testTarget": info.test_target,
            "strings": i18n::strings(zh),
        })
    }

    fn execute_maven_command_line(
        &mut self,
        view_id: &str,
        raw_cmd: &str,
        debug: bool,
        save_config: bool,
        config_name: Option<String>,
        ctx: &Invocation,
    ) -> Result<(), Error> {
        let is_root = view_id == VIEW_QUICK_RUN_ROOT;
        let info = self.capture_quick_run_context(view_id, is_root, ctx);
        let Some(pom) = info.module_pom.clone() else {
            return Err(Error::NotFound(
                "No Maven module pom.xml found in workspace".into(),
            ));
        };

        let macro_ctx = MacroContext {
            module_name: &info.module_title,
            modules_list: &info.all_module_names,
            version: &info.module_version,
            test: info.test_target.as_ref(),
        };
        let expanded = expand_command_line(raw_cmd, &self.settings.aliases, &macro_ctx);

        let goals = tokenize_args(&expanded);
        if goals.is_empty() {
            return Err(Error::Invalid("Maven goal command line is empty".into()));
        }
        let goals_with_pom = with_pom_file_arg(&pom, &goals);

        if self.settings.run_in_terminal && !debug && !save_config {
            let cwd = info
                .module_dir
                .clone()
                .unwrap_or_else(|| parent_dir_rel_of(&pom));
            let title = format!("{} ({})", self.settings.terminal_command, info.module_title);
            return run_maven_in_terminal(
                "maven-helper:quick-run",
                &title,
                &self.settings.terminal_command,
                &goals_with_pom,
                &cwd,
            );
        }

        let Some(runner_pom) = info.runner_pom.clone() else {
            let msg = if debug || save_config {
                format!(
                    "Cannot debug or create a Run Configuration for `{pom}` because it is not linked in OpenIDEA's Maven model. Link the POM in Maven Projects (or place a linked pom.xml in the same directory)."
                )
            } else {
                format!(
                    "Cannot run `{pom}` with OpenIDEA's built-in Maven runner because no linked Maven module exists for it. Enable 'Run goals in integrated terminal' in Maven Helper settings (requires process:mvn or process:mvnd), or link the POM in Maven Projects."
                )
            };
            host::notify(NotificationLevel::Warning, "Maven Helper", &msg);
            return Err(Error::Failed(msg));
        };

        host::run_maven(&MavenRunRequest {
            pom: runner_pom,
            goals: goals_with_pom,
            debug,
            name: config_name.or_else(|| Some(format!("{} [{}]", info.module_title, expanded))),
            save_configuration: save_config,
        })
    }

    fn run_test_file_command(&mut self, debug: bool, ctx: &Invocation) -> Result<(), Error> {
        self.refresh_settings();
        let editor = ctx
            .editor()
            .ok_or_else(|| Error::NotFound("Focus a Java or Kotlin test file first".into()))?;
        let path = editor.path();
        let doc = editor.document()?;
        let caret_line = editor
            .selections()
            .ok()
            .and_then(|s| s.first().map(|r| r.end.line))
            .unwrap_or(0);
        let target = extract_test_target(&path, &doc.text, caret_line).ok_or_else(|| {
            Error::Failed("Active file does not look like a Java/Kotlin test class".into())
        })?;

        let proj = ctx
            .project()
            .ok_or_else(|| Error::NotFound("No open project".into()))?;
        let root = proj.root().ok();
        let projects = self.load_projects(&proj);
        let module = resolve_current_module(&projects, &[], Some(&path), root.as_deref())
            .ok_or_else(|| {
                Error::NotFound("Active test file is not inside a Maven module".into())
            })?;
        let pom_rel = to_project_rel(&module.pom, root.as_deref());
        let dir_rel = to_project_rel(&module.dir, root.as_deref());
        let cfg = self.inspect_test_config_chain(&pom_rel, ctx);
        let goals = with_pom_file_arg(
            &pom_rel,
            &build_test_file_goals(&cfg, &target, target.method_name.is_some()),
        );

        if self.settings.run_in_terminal && !debug {
            let title = format!("Test {}", target.class_name);
            return run_maven_in_terminal(
                "maven-helper:test",
                &title,
                &self.settings.terminal_command,
                &goals,
                &dir_rel,
            );
        }

        let label = format!("Test {}", target.class_with_method());
        host::run_maven(&MavenRunRequest {
            pom: pom_rel,
            goals,
            debug,
            name: Some(label),
            save_configuration: false,
        })
    }

    fn apply_pom_edit(
        &mut self,
        pom_path: &str,
        range: Range,
        replacement: String,
        ctx: &Invocation,
    ) -> Result<(), Error> {
        let root = ctx.project().and_then(|p| p.root().ok());
        let pom_rel = to_project_rel(pom_path, root.as_deref());
        if let Some(editor) = ctx.editor()
            && to_project_rel(&editor.path(), root.as_deref()) == pom_rel
        {
            let doc = editor.document()?;
            editor.apply_edits(
                doc.version,
                &[TextEdit {
                    range,
                    text: replacement,
                }],
            )?;
            return Ok(());
        }
        let proj = ctx
            .project()
            .ok_or_else(|| Error::NotFound("No open project to edit pom.xml".into()))?;
        let target_path = if proj.read_file(&pom_rel).is_ok() {
            pom_rel.clone()
        } else if let Some(ref r) = root {
            let abs = format!("{}/{}", norm_path(r), pom_rel);
            if proj.read_file(&abs).is_ok() {
                abs
            } else {
                pom_rel.clone()
            }
        } else {
            pom_rel.clone()
        };
        let current = proj.read_file(&target_path)?;
        let updated = apply_range_to_string(&current, range, &replacement);
        proj.write_file(&target_path, &updated)?;
        Ok(())
    }
}

fn pom_file_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed)
}

pub fn is_pom_file_path(path: &str) -> bool {
    let name = pom_file_name(path);
    name == "pom.xml" || (name.starts_with("pom-") && name.ends_with(".xml"))
}

fn goals_have_pom_flag(goals: &[String]) -> bool {
    goals
        .iter()
        .any(|g| g == "-f" || g == "--file" || g.starts_with("--file=") || g.starts_with("-f="))
}

fn with_pom_file_arg(pom_rel: &str, goals: &[String]) -> Vec<String> {
    let file_name = pom_file_name(pom_rel);
    if file_name.is_empty() || file_name == "pom.xml" || goals_have_pom_flag(goals) {
        return goals.to_vec();
    }
    let mut out = Vec::with_capacity(goals.len() + 2);
    out.push("-f".to_owned());
    out.push(file_name.to_owned());
    out.extend(goals.iter().cloned());
    out
}

fn parent_dir_rel_of(rel: &str) -> String {
    let norm = norm_path(rel);
    norm.rsplit_once('/')
        .map(|(dir, _)| dir.to_owned())
        .unwrap_or_default()
}

fn resolve_relative_pom(cur_pom_rel: &str, rel_path: &str) -> String {
    let base_dir = parent_dir_rel_of(cur_pom_rel);
    let target = norm_path(rel_path);
    let mut parts: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let joined = parts.join("/");
    if joined.ends_with(".xml") {
        joined
    } else if joined.is_empty() {
        "pom.xml".to_owned()
    } else {
        format!("{joined}/pom.xml")
    }
}

fn position_to_byte_offset(src: &str, pos: Position) -> usize {
    let mut line = 0u32;
    let mut line_start = 0usize;
    if pos.line > 0 {
        for (idx, b) in src.bytes().enumerate() {
            if b == b'\n' {
                line += 1;
                if line == pos.line {
                    line_start = idx + 1;
                    break;
                }
            }
        }
        if line < pos.line {
            return src.len();
        }
    }
    let mut utf16 = 0u32;
    for (rel, ch) in src[line_start..].char_indices() {
        if ch == '\n' || utf16 >= pos.character {
            return line_start + rel;
        }
        utf16 += ch.len_utf16() as u32;
    }
    src.len()
}

pub fn apply_range_to_string(src: &str, range: Range, replacement: &str) -> String {
    let start = position_to_byte_offset(src, range.start);
    let end = position_to_byte_offset(src, range.end).max(start);
    let mut out = String::with_capacity(src.len() - (end - start) + replacement.len());
    out.push_str(&src[..start]);
    out.push_str(replacement);
    out.push_str(&src[end..]);
    out
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnalyzerMsg {
    op: String,
    #[serde(default)]
    tab_id: String,
    #[serde(default)]
    pom_path: String,
    #[serde(default)]
    pom_file_name: String,
    #[serde(default)]
    pom_xml_text: String,
    #[serde(default)]
    doc_version: Option<u64>,
    #[serde(default)]
    selected_key: Option<String>,
    #[serde(default)]
    view_mode: Option<AnalyzerViewMode>,
    #[serde(default)]
    show_group_id: Option<bool>,
    #[serde(default)]
    show_size: Option<bool>,
    #[serde(default)]
    filter_tree: Option<bool>,
    #[serde(default)]
    hide_tests: Option<bool>,
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    commit_search: bool,
    #[serde(default)]
    group_id: String,
    #[serde(default)]
    artifact_id: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    root_direct_group: Option<String>,
    #[serde(default)]
    root_direct_artifact: Option<String>,
    #[serde(default)]
    state: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuickRunMsg {
    op: String,
    #[serde(default)]
    command_line: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    from_index: Option<usize>,
    #[serde(default)]
    to_index: Option<usize>,
    #[serde(default)]
    debug: bool,
    #[serde(default)]
    save_configuration: bool,
}

impl Plugin for MavenHelperPlugin {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        self.refresh_settings();
        self.ui_state = AnalyzerUiState::load();
        if host::storage::get(STORAGE_IS_POM).ok().flatten().as_deref() == Some("1") {
            self.set_is_pom(true);
        }
        let _ = host::subscribe(EventKind::FileOpened);
        let _ = host::subscribe(EventKind::EditorFocused);
        let _ = host::subscribe(EventKind::FileSaved);
        let _ = host::subscribe(EventKind::BuildSynced);
        let _ = host::subscribe(EventKind::SettingsChanged);
        let _ = host::subscribe(EventKind::ProblemsChangedPaths);
        let _ = host::subscribe(EventKind::ProjectClosed);
        let _ = host::subscribe_paths(
            "file-saved",
            &["pom.xml", "**/pom.xml", "pom-*.xml", "**/pom-*.xml"],
        );
        Ok(())
    }

    fn run_command(
        &mut self,
        id: &str,
        ctx: &Invocation,
        _arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        self.sync_is_pom(ctx);
        match id {
            "quick-run" => {
                self.capture_quick_run_context(VIEW_QUICK_RUN, false, ctx);
                host::reveal_view(VIEW_QUICK_RUN)?;
                let payload = self.build_quick_run_payload(VIEW_QUICK_RUN, ctx);
                let _ = host::post_view_message(VIEW_QUICK_RUN, &payload.to_string());
                Ok(None)
            }
            "quick-run-root" => {
                self.capture_quick_run_context(VIEW_QUICK_RUN_ROOT, true, ctx);
                host::reveal_view(VIEW_QUICK_RUN_ROOT)?;
                let payload = self.build_quick_run_payload(VIEW_QUICK_RUN_ROOT, ctx);
                let _ = host::post_view_message(VIEW_QUICK_RUN_ROOT, &payload.to_string());
                Ok(None)
            }
            "open-dependency-analyzer" => {
                let Some(pom) = self.resolve_pom_for_command(ctx) else {
                    let msg = "No pom.xml found in current Maven module";
                    let _ = host::message(NotificationLevel::Error, "Maven Helper", msg);
                    return Err(Error::NotFound(msg.into()));
                };
                self.open_dependency_analyzer_with_reveal(&pom, ctx, host::reveal_view)?;
                Ok(None)
            }
            "open-dependency-analyzer-tab" => {
                let Some(pom) = self.resolve_pom_for_command(ctx) else {
                    let msg = "No pom.xml found in current Maven module";
                    let _ = host::message(NotificationLevel::Error, "Maven Helper", msg);
                    return Err(Error::NotFound(msg.into()));
                };
                self.open_analyzer_web_tab(&pom, ctx)?;
                Ok(None)
            }
            "run-test-file" => {
                self.run_test_file_command(false, ctx)?;
                Ok(None)
            }
            "debug-test-file" => {
                self.run_test_file_command(true, ctx)?;
                Ok(None)
            }
            "open-terminal" => {
                self.refresh_settings();
                let proj = ctx
                    .project()
                    .ok_or_else(|| Error::NotFound("No open project".into()))?;
                let root = proj.root().ok();
                let projects = self.load_projects(&proj);
                let selected = ctx.selected_paths();
                let editor_path = ctx.editor().map(|e| e.path());
                let cwd = resolve_current_module(
                    &projects,
                    &selected,
                    editor_path.as_deref(),
                    root.as_deref(),
                )
                .map(|m| to_project_rel(&m.dir, root.as_deref()))
                .unwrap_or_default();
                open_module_terminal(root.as_deref(), &cwd)?;
                Ok(None)
            }
            "reimport" => {
                self.reload_maven_with_task()?;
                self.stale_poms.clear();
                self.refresh_all_open_analyzers(ctx);
                Ok(None)
            }
            "open-settings" => {
                host::open_settings(None)?;
                Ok(None)
            }
            other => Err(Error::NotFound(format!(
                "Unknown Maven Helper command: {other}"
            ))),
        }
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        self.sync_is_pom(ctx);
        let mut refresh_analyzers = false;
        for ev in events {
            match ev {
                Event::EditorFocused(path) => {
                    self.set_is_pom(path.as_deref().is_some_and(is_pom_file_path));
                }
                Event::FileOpened(path) if is_pom_file_path(path) => {
                    self.set_is_pom(true);
                }
                Event::FileSaved(path) if is_pom_file_path(path) => {
                    let root = ctx.project().and_then(|p| p.root().ok());
                    let rel = to_project_rel(path, root.as_deref());
                    self.stale_poms.insert(rel.clone());
                    let msg = json!({
                        "op": "stale",
                        "pomPath": rel,
                        "stale": true,
                    })
                    .to_string();
                    self.post_analyzer_message_to(None, &rel, &msg);
                }
                Event::Other { kind, data } if kind == "build-synced" => {
                    if let Ok(v) = serde_json::from_str::<Value>(data)
                        && v.get("tool").and_then(Value::as_str) == Some("maven")
                    {
                        self.reimport_task = None;
                        self.reimport_cancelled = false;
                        self.stale_poms.clear();
                        refresh_analyzers = true;
                    }
                }
                Event::Other { kind, data } if kind == "task-cancelled" => {
                    let cancelled_id = serde_json::from_str::<String>(data)
                        .ok()
                        .unwrap_or_else(|| data.trim().to_owned());
                    if cancelled_id == REIMPORT_TASK_ID {
                        self.reimport_task = None;
                        self.reimport_cancelled = true;
                        let body = if self.is_zh() {
                            "已取消 Maven 重新导入。"
                        } else {
                            "Maven reimport cancelled."
                        };
                        host::notify(NotificationLevel::Info, "Maven Helper", body);
                    }
                }
                Event::ProblemsChangedPaths(ProblemsChangedPaths { paths, full }) => {
                    if *full {
                        refresh_analyzers = true;
                    } else {
                        let root = ctx.project().and_then(|p| p.root().ok());
                        let matched_poms: Vec<String> = paths
                            .iter()
                            .filter(|p| is_pom_file_path(p))
                            .map(|p| to_project_rel(p, root.as_deref()))
                            .collect();
                        if !matched_poms.is_empty() {
                            self.refresh_analyzers_for_poms(&matched_poms, ctx);
                        }
                    }
                }
                Event::Other { kind, .. } if kind == "settings-changed" => {
                    self.refresh_settings();
                    refresh_analyzers = true;
                }
                Event::ProjectClosed(closed_root) => {
                    let prefix = format!("{}::", norm_path(closed_root));
                    self.transient_view_states
                        .retain(|k, _| !k.starts_with(&prefix));
                    if host::projects().is_ok_and(|ps| ps.is_empty()) {
                        self.tabs.clear();
                        self.open_web_tabs.clear();
                        self.reimport_task = None;
                        self.reimport_cancelled = false;
                        self.set_is_pom(false);
                    }
                }
                _ => {}
            }
        }
        if refresh_analyzers {
            self.refresh_all_open_analyzers(ctx);
        }
    }
}

impl Views for MavenHelperPlugin {
    fn render(
        &mut self,
        view: &str,
        _viewport: Option<Viewport>,
        ctx: &Invocation,
    ) -> Result<View, Error> {
        self.sync_is_pom(ctx);
        let label = match view {
            VIEW_ANALYZER | VIEW_ANALYZER_TAB => {
                let pom = self
                    .resolve_pom_for_command(ctx)
                    .unwrap_or_else(|| "pom.xml".into());
                format!("Dependency Analyzer ({pom})")
            }
            VIEW_QUICK_RUN => "Run Maven Goal".into(),
            VIEW_QUICK_RUN_ROOT => "Run Maven Goal on Root Module".into(),
            other => format!("Maven Helper: {other}"),
        };
        Ok(View::message(&label))
    }

    fn handle(&mut self, view: &str, event: ViewEvent, ctx: &Invocation) -> Result<(), Error> {
        self.sync_is_pom(ctx);
        if view == VIEW_ANALYZER_TAB {
            if let Some(closed_key) = event.tab_closed() {
                self.open_web_tabs.remove(&closed_key);
                self.tabs.remove(&closed_key);
                self.tabs
                    .retain(|_, tc| norm_path(&tc.pom_path) != norm_path(&closed_key));
                return Ok(());
            }
            if let Some(vis) = event.tab_visibility() {
                if vis.visible {
                    self.open_web_tabs
                        .entry(vis.key.clone())
                        .or_insert_with(|| vis.key);
                }
                return Ok(());
            }
            if let Some(tm) = event.tab_message() {
                let msg: AnalyzerMsg = serde_json::from_str(&tm.text)
                    .map_err(|e| Error::Invalid(format!("Invalid analyzer message: {e}")))?;
                return self.handle_analyzer_message(msg, Some(&tm.key), ctx);
            }
            return Ok(());
        }

        let ViewEvent::Message(raw) = event else {
            return Ok(());
        };

        if view == VIEW_ANALYZER {
            let msg: AnalyzerMsg = serde_json::from_str(&raw)
                .map_err(|e| Error::Invalid(format!("Invalid analyzer message: {e}")))?;
            return self.handle_analyzer_message(msg, None, ctx);
        }

        if view == VIEW_QUICK_RUN || view == VIEW_QUICK_RUN_ROOT {
            let msg: QuickRunMsg = serde_json::from_str(&raw)
                .map_err(|e| Error::Invalid(format!("Invalid quick-run message: {e}")))?;
            let is_root = view == VIEW_QUICK_RUN_ROOT;
            match msg.op.as_str() {
                "ready" => {
                    let payload = self.build_quick_run_payload(view, ctx);
                    let _ = host::post_view_message(view, &payload.to_string());
                }
                "runGoal" => {
                    let name = (!msg.name.trim().is_empty()).then(|| msg.name.clone());
                    self.execute_maven_command_line(
                        view,
                        &msg.command_line,
                        msg.debug,
                        msg.save_configuration,
                        name,
                        ctx,
                    )?;
                }
                "runTestFile" => {
                    self.run_test_file_command(msg.debug, ctx)?;
                }
                "saveGoal" => {
                    let cmd = msg.command_line.trim();
                    if !cmd.is_empty() {
                        let entry = GoalEntry {
                            command_line: cmd.to_owned(),
                            name: msg.name.trim().to_owned(),
                        };
                        match msg.index {
                            Some(i) if i < self.settings.goals.len() => {
                                self.settings.goals[i] = entry
                            }
                            _ => self.settings.goals.push(entry),
                        }
                        save_stored_goals(&self.settings.goals);
                        let payload = self.build_quick_run_payload(view, ctx);
                        let _ = host::post_view_message(view, &payload.to_string());
                    }
                }
                "deleteGoal" => {
                    if let Some(idx) = msg.index
                        && idx < self.settings.goals.len()
                    {
                        self.settings.goals.remove(idx);
                        save_stored_goals(&self.settings.goals);
                        let payload = self.build_quick_run_payload(view, ctx);
                        let _ = host::post_view_message(view, &payload.to_string());
                    }
                }
                "moveGoal" => {
                    if let (Some(from), Some(to)) = (msg.from_index, msg.to_index)
                        && from < self.settings.goals.len()
                        && to < self.settings.goals.len()
                        && from != to
                    {
                        let item = self.settings.goals.remove(from);
                        self.settings.goals.insert(to, item);
                        save_stored_goals(&self.settings.goals);
                        let payload = self.build_quick_run_payload(view, ctx);
                        let _ = host::post_view_message(view, &payload.to_string());
                    }
                }
                "openTerminal" => {
                    let info = self.capture_quick_run_context(view, is_root, ctx);
                    let root = ctx.project().and_then(|p| p.root().ok());
                    let cwd = info.module_dir.unwrap_or_default();
                    open_module_terminal(root.as_deref(), &cwd)?;
                }
                "reimport" => {
                    self.reload_maven_with_task()?;
                    self.stale_poms.clear();
                    self.refresh_all_open_analyzers(ctx);
                }
                "openSettings" => {
                    host::open_settings(None)?;
                }
                _ => {}
            }
        }

        Ok(())
    }
}

impl RunAnything for MavenHelperPlugin {
    fn suggest(&mut self, _project: &str, prefix: &str, text: &str) -> Vec<RunAnythingItem> {
        let query = text
            .strip_prefix(prefix)
            .unwrap_or(text)
            .trim()
            .to_ascii_lowercase();
        let mut items = Vec::new();
        for g in &self.settings.goals {
            if query.is_empty()
                || g.command_line.to_ascii_lowercase().contains(&query)
                || g.name.to_ascii_lowercase().contains(&query)
            {
                items.push(RunAnythingItem {
                    label: format!("{prefix} {}", g.command_line),
                    detail: (!g.name.is_empty() && g.name != g.command_line)
                        .then(|| g.name.clone()),
                    line: Some(format!("{prefix} {}", g.command_line)),
                });
            }
        }
        let builtins = [
            ("reimport", "Reimport Maven Projects"),
            ("terminal", "Open Terminal at Maven Module Path"),
            ("analyzer", "Open Dependency Analyzer"),
        ];
        for (cmd, desc) in builtins {
            if query.is_empty() || cmd.contains(&query) {
                items.push(RunAnythingItem {
                    label: format!("{prefix} {cmd}"),
                    detail: Some(desc.into()),
                    line: Some(format!("{prefix} {cmd}")),
                });
            }
        }
        items
    }

    fn run(&mut self, project: &str, prefix: &str, line: &str) -> bool {
        let rest = line.strip_prefix(prefix).unwrap_or(line).trim();
        if rest.is_empty() {
            return false;
        }
        let projects = self.cached_projects.get(&norm_path(project));
        let root_module =
            projects.and_then(|ps| resolve_root_module(ps, ps.first(), Some(project)));
        let pom = root_module
            .map(|m| to_project_rel(&m.pom, Some(project)))
            .unwrap_or_else(|| "pom.xml".to_owned());
        let dir = root_module
            .map(|m| to_project_rel(&m.dir, Some(project)))
            .unwrap_or_default();

        match rest {
            "reimport" => {
                let ok = self.reload_maven_with_task().is_ok();
                if ok {
                    self.stale_poms.clear();
                }
                ok
            }
            "terminal" => open_module_terminal(Some(project), &dir).is_ok(),
            "analyzer" => {
                let _ = host::open_location(&pom, 0, 0);
                match host::reveal_view(VIEW_ANALYZER) {
                    Ok(()) => true,
                    Err(Error::NotFound(_)) => self.open_analyzer_web_tab_only(&pom).is_ok(),
                    Err(_) => false,
                }
            }
            _ => {
                let raw_goals = tokenize_args(rest);
                if raw_goals.is_empty() {
                    return false;
                }
                let goals = with_pom_file_arg(&pom, &raw_goals);
                if self.settings.run_in_terminal {
                    return run_maven_in_terminal(
                        "maven-helper:run-anything",
                        "Maven Helper",
                        &self.settings.terminal_command,
                        &goals,
                        &dir,
                    )
                    .is_ok();
                }
                host::run_maven(&MavenRunRequest {
                    pom,
                    goals,
                    debug: false,
                    name: Some(format!("mh {rest}")),
                    save_configuration: false,
                })
                .is_ok()
            }
        }
    }
}

fn open_module_terminal(root: Option<&str>, dir_rel: &str) -> Result<(), Error> {
    let target = if dir_rel.is_empty() {
        root.map(str::to_owned)
    } else if std::path::Path::new(dir_rel).is_absolute() {
        Some(dir_rel.to_owned())
    } else {
        root.map(|r| {
            let trimmed = r.trim_end_matches(['/', '\\']);
            let rel = dir_rel.trim_start_matches(['/', '\\']);
            if trimmed.is_empty() {
                rel.to_owned()
            } else {
                format!("{trimmed}/{rel}")
            }
        })
    };
    host::execute_command("terminal.openAt", target.as_deref()).map(|_| ())
}

fn run_maven_in_terminal(
    key: &str,
    title: &str,
    terminal_cmd: &str,
    goals: &[String],
    cwd_rel: &str,
) -> Result<(), Error> {
    let mut parts = tokenize_args(terminal_cmd);
    if parts.is_empty() {
        return Err(Error::Invalid("Maven terminal command is empty".into()));
    }
    let program = parts.remove(0);
    if !matches!(program.as_str(), "mvn" | "mvnd") {
        return Err(Error::Invalid(format!(
            "Unsupported terminal executable `{program}`: only `mvn` and `mvnd` are permitted (disable 'Run goals in integrated terminal' to use ./mvnw via the built-in runner)"
        )));
    }
    let cmd = openidea_plugin::host::Command::new(&program)
        .args(parts)
        .args(goals);
    let cwd = if std::path::Path::new(cwd_rel).is_absolute() {
        ""
    } else {
        cwd_rel
    };
    host::open_terminal_session_in(key, title, &cmd, cwd).map(|_| ())
}

register_plugin!(MavenHelperPlugin, views, run_anything);

#[cfg(test)]
mod tests {
    use super::*;
    use analyzer::build_snapshot;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::{
        Appearance, DependencyStatus, MavenDependencyNode, MavenPluginInfo, MavenProjectInfo,
    };

    fn dep(g: &str, a: &str, v: &str, scope: &str, parent: Option<u32>) -> MavenDependencyNode {
        MavenDependencyNode {
            group: g.into(),
            artifact: a.into(),
            version: v.into(),
            kind: "jar".into(),
            classifier: None,
            scope: scope.into(),
            optional: false,
            status: DependencyStatus::Resolved,
            requested_version: None,
            size_bytes: Some(1024),
            parent,
        }
    }

    #[test]
    fn pom_exclude_and_remove_edits_preserve_structure() {
        let pom = "\
<project>
    <groupId>com.example</groupId>
    <artifactId>app</artifactId>
    <version>1.0.0</version>
    <dependencies>
        <dependency>
            <groupId>org.springframework.boot</groupId>
            <artifactId>spring-boot-starter-web</artifactId>
            <version>3.2.0</version>
        </dependency>
    </dependencies>
</project>
";
        let (range, repl) = build_exclude_edit(
            pom,
            "org.springframework.boot",
            "spring-boot-starter-web",
            "ch.qos.logback",
            "logback-classic",
        )
        .unwrap()
        .expect("should produce exclusions edit");
        let after_exclude = apply_range_to_string(pom, range, &repl);
        assert!(after_exclude.contains("<exclusions>"));
        assert!(after_exclude.contains("<groupId>ch.qos.logback</groupId>"));
        assert!(after_exclude.contains("<artifactId>logback-classic</artifactId>"));

        // Second exclude appends into existing <exclusions> and skips duplicates
        assert!(
            build_exclude_edit(
                &after_exclude,
                "org.springframework.boot",
                "spring-boot-starter-web",
                "ch.qos.logback",
                "logback-classic",
            )
            .unwrap()
            .is_none()
        );

        let (r2, rep2) = build_exclude_edit(
            &after_exclude,
            "org.springframework.boot",
            "spring-boot-starter-web",
            "org.slf4j",
            "slf4j-api",
        )
        .unwrap()
        .expect("second exclusion");
        let after_second = apply_range_to_string(&after_exclude, r2, &rep2);
        assert_eq!(after_second.matches("<exclusions>").count(), 1);
        assert_eq!(after_second.matches("<exclusion>").count(), 2);

        let (rm_range, rm_repl) = build_remove_dependency_edit(
            &after_second,
            "org.springframework.boot",
            "spring-boot-starter-web",
        )
        .unwrap()
        .expect("remove edit");
        let after_remove = apply_range_to_string(&after_second, rm_range, &rm_repl);
        assert!(!after_remove.contains("spring-boot-starter-web"));
    }

    #[test]
    fn analyzer_detects_conflicts_hides_tests_and_builds_reverse_paths() {
        let mut nodes = vec![
            dep("com.example", "app", "1.0", "", None),
            dep(
                "org.springframework",
                "spring-web",
                "6.1.0",
                "compile",
                Some(0),
            ),
            dep("org.slf4j", "slf4j-api", "2.0.12", "compile", Some(1)),
            dep("com.example", "helper-test", "1.0.0", "test", Some(0)),
        ];
        let mut conflict = dep("org.slf4j", "slf4j-api", "2.0.12", "test", Some(3));
        conflict.status = DependencyStatus::OmittedForConflict;
        conflict.requested_version = Some("1.7.36".into());
        conflict.size_bytes = Some(4096);
        nodes.push(conflict);

        let settings = Settings::default();
        let mut state = AnalyzerUiState {
            view_mode: AnalyzerViewMode::Conflicts,
            hide_tests: false,
            show_size: true,
            ..Default::default()
        };
        let snap = build_snapshot(
            "t1",
            "/proj/pom.xml",
            "app",
            &nodes,
            true,
            false,
            &state,
            &settings,
            Some("org.slf4j:slf4j-api"),
            i18n::strings(false),
        );
        assert_eq!(snap.counts.conflict_count, 1);
        assert_eq!(snap.items[0].artifact_id, "slf4j-api");
        assert_eq!(snap.items[0].winning_version, "2.0.12");
        assert_eq!(
            snap.items[0].conflicting_versions,
            vec!["1.7.36".to_owned()]
        );
        // Reverse tree: root = slf4j-api -> children include spring-web (compile) and helper-test (test)
        assert_eq!(snap.usage_tree.len(), 2);

        // Enabling Hide Test Scope removes the test-scoped conflict branch
        state.hide_tests = true;
        let filtered = build_snapshot(
            "t1",
            "/proj/pom.xml",
            "app",
            &nodes,
            true,
            false,
            &state,
            &settings,
            None,
            i18n::strings(false),
        );
        assert_eq!(filtered.counts.conflict_count, 0);
        assert!(filtered.items.is_empty());
    }

    #[test]
    fn goals_macro_and_test_file_extraction() {
        let java = "\
package com.example.service;

import org.junit.jupiter.api.Test;

public class UserServiceTest {
    @Test
    void loadsUserById() {
        assert true;
    }
}
";
        let target = extract_test_target(
            "/proj/src/test/java/com/example/service/UserServiceTest.java",
            java,
            7,
        )
        .expect("test target");
        assert_eq!(target.class_name, "UserServiceTest");
        assert_eq!(
            target.full_class_name,
            "com.example.service.UserServiceTest"
        );
        assert_eq!(target.method_name.as_deref(), Some("loadsUserById"));

        let aliases = vec![settings::AliasEntry {
            from: "fastinstall".into(),
            to: "clean install -T 1C -DskipTests".into(),
        }];
        let ctx = MacroContext {
            module_name: "core-api",
            modules_list: "root,core-api",
            version: "1.2.3",
            test: Some(&target),
        };
        assert_eq!(
            expand_command_line("fastinstall -pl $moduleName$ -Dtest=$classWithMethod$", &aliases, &ctx),
            "clean install -T 1C -DskipTests -pl core-api -Dtest=com.example.service.UserServiceTest#loadsUserById".replace("com.example.service.", "")
        );
        assert_eq!(
            expand_command_line("-Dtest=$fullClassWithMethod$", &[], &ctx),
            "-Dtest=com.example.service.UserServiceTest#loadsUserById"
        );
    }

    #[test]
    fn mock_host_end_to_end_commands_and_views() {
        let host = MockHost::install();
        host.set_project_root(Some("/proj"));
        let pom_text = "\
<project>
  <groupId>com.example</groupId>
  <artifactId>root</artifactId>
  <version>1.0.0</version>
  <dependencies>
    <dependency>
      <groupId>org.apache.commons</groupId>
      <artifactId>commons-lang3</artifactId>
      <version>3.14.0</version>
    </dependency>
  </dependencies>
</project>
";
        host.add_file("/proj/pom.xml", pom_text);
        host.set_maven_projects(vec![MavenProjectInfo {
            pom: "pom.xml".into(),
            dir: String::new(),
            group_id: "com.example".into(),
            artifact_id: "root".into(),
            version: "1.0.0".into(),
            packaging: "jar".into(),
            display_name: "root".into(),
            parent: None,
            modules: vec![],
            aggregated: true,
            plugins: vec![MavenPluginInfo {
                group_id: "org.springframework.boot".into(),
                artifact_id: "spring-boot-maven-plugin".into(),
                version: Some("3.2.0".into()),
                prefix: "spring-boot".into(),
                goals: vec!["run".into()],
            }],
            profiles: vec![],
            synced: true,
            stale: false,
        }]);
        host.set_maven_dependencies(
            "pom.xml",
            vec![
                dep("com.example", "root", "1.0.0", "", None),
                dep(
                    "org.apache.commons",
                    "commons-lang3",
                    "3.14.0",
                    "compile",
                    Some(0),
                ),
            ],
        );

        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        // Trigger Quick Run popup
        plugin.run_command("quick-run", &inv, None).unwrap();
        assert_eq!(host.revealed_views(), vec![VIEW_QUICK_RUN.to_owned()]);

        // Execute a goal from the popup WebView
        plugin
            .handle(
                VIEW_QUICK_RUN,
                ViewEvent::Message(
                    r#"{"op":"runGoal","commandLine":"spring-boot:run","name":"Boot"}"#.into(),
                ),
                &inv,
            )
            .unwrap();
        assert_eq!(host.maven_runs().len(), 1);
        assert_eq!(host.maven_runs()[0].goals, vec!["spring-boot:run"]);

        // Analyzer Jump to Source & Exclude/Remove roundtrip
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    r#"{"op":"ready","tabId":"tab1","pomPath":"/proj/pom.xml"}"#.into(),
                ),
                &inv,
            )
            .unwrap();
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    r#"{"op":"jumpToSource","tabId":"tab1","pomPath":"/proj/pom.xml","groupId":"org.apache.commons","artifactId":"commons-lang3"}"#.into(),
                ),
                &inv,
            )
            .unwrap();
        assert!(!host.opened_locations().is_empty());

        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    r#"{"op":"exclude","tabId":"tab1","pomPath":"/proj/pom.xml","groupId":"ch.qos.logback","artifactId":"logback-classic","rootDirectGroup":"org.apache.commons","rootDirectArtifact":"commons-lang3"}"#.into(),
                ),
                &inv,
            )
            .unwrap();
        let updated_pom = inv.project().unwrap().read_file("/proj/pom.xml").unwrap();
        assert!(updated_pom.contains("<artifactId>logback-classic</artifactId>"));

        // Run Anything
        let sugg = plugin.suggest("/proj", "mh", "mh clean");
        assert!(!sugg.is_empty());
        assert!(plugin.run("/proj", "mh", "mh reimport"));
        assert_eq!(host.maven_reloads(), 1);

        // Open Terminal & Run Test File
        let opened_dirs = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened_dirs_ref = std::rc::Rc::clone(&opened_dirs);
        host.on_command("terminal.openAt", move |arg| {
            opened_dirs_ref.borrow_mut().push(arg.map(str::to_owned));
            Ok(None)
        });
        plugin.run_command("open-terminal", &inv, None).unwrap();
        assert_eq!(*opened_dirs.borrow(), vec![Some("/proj".to_owned())]);

        let test_src = "\
package com.example;
import org.junit.jupiter.api.Test;
class AppTest {
  @Test
  void works() {}
}
";
        host.open_editor(
            "/proj/src/test/java/com/example/AppTest.java",
            "java",
            test_src,
            &[(4, 4, 4, 4)],
        );
        let inv2 = host.invocation();
        plugin.run_command("run-test-file", &inv2, None).unwrap();
        let last_run = host.maven_runs().pop().unwrap();
        assert_eq!(last_run.pom, "pom.xml");
        assert_eq!(last_run.goals[0], "test-compile");
        assert_eq!(last_run.goals[1], "surefire:test");
        assert_eq!(last_run.goals[2], "-Dtest=com.example.AppTest#works");
        assert!(!last_run.debug);

        // FileSaved -> stale -> BuildSynced -> refreshed (normalized to project-relative)
        plugin.handle_events(&[Event::FileSaved("/proj/pom.xml".into())], &inv2);
        assert!(plugin.stale_poms.contains("pom.xml"));
        plugin.handle_events(
            &[Event::Other {
                kind: "build-synced".into(),
                data: r#"{"tool":"maven","ok":true}"#.into(),
            }],
            &inv2,
        );
        assert!(!plugin.stale_poms.contains("pom.xml"));

        // Remove Dependency removes <dependency> block cleanly
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    r#"{"op":"removeDependency","tabId":"tab1","pomPath":"pom.xml","groupId":"org.apache.commons","artifactId":"commons-lang3"}"#.into(),
                ),
                &inv,
            )
            .unwrap();
        let after_rm = inv.project().unwrap().read_file("pom.xml").unwrap();
        assert!(!after_rm.contains("commons-lang3"));
    }

    #[test]
    fn resolves_multimodule_relative_paths_parent_pom_jump_doc_edits_and_goal_reorder() {
        let host = MockHost::install();
        host.set_project_root(Some("/repo"));
        let root_pom = "\
<project>
  <groupId>com.example</groupId>
  <artifactId>parent</artifactId>
  <version>1.0</version>
  <properties><skipTests>true</skipTests></properties>
  <dependencyManagement>
    <dependencies>
      <dependency>
        <groupId>com.google.guava</groupId>
        <artifactId>guava</artifactId>
        <version>33.0.0-jre</version>
      </dependency>
    </dependencies>
  </dependencyManagement>
</project>
";
        let sub_pom = "\
<project>
  <parent>
    <groupId>com.example</groupId>
    <artifactId>parent</artifactId>
    <version>1.0</version>
  </parent>
  <artifactId>service-b</artifactId>
  <profiles>
    <profile>
      <id>dev</id>
      <dependencies>
        <dependency>
          <groupId>org.slf4j</groupId>
          <artifactId>slf4j-api</artifactId>
          <version>2.0.12</version>
        </dependency>
      </dependencies>
    </profile>
  </profiles>
</project>
";
        host.add_file("pom.xml", root_pom);
        host.add_file("service-b/pom.xml", sub_pom);
        host.set_maven_projects(vec![
            MavenProjectInfo {
                pom: "pom.xml".into(),
                dir: String::new(),
                group_id: "com.example".into(),
                artifact_id: "parent".into(),
                version: "1.0".into(),
                packaging: "pom".into(),
                display_name: "parent".into(),
                parent: None,
                modules: vec!["service-b/pom.xml".into()],
                aggregated: true,
                plugins: vec![],
                profiles: vec![],
                synced: true,
                stale: false,
            },
            MavenProjectInfo {
                pom: "service-b/pom.xml".into(),
                dir: "service-b".into(),
                group_id: "com.example".into(),
                artifact_id: "service-b".into(),
                version: "1.0".into(),
                packaging: "jar".into(),
                display_name: "service-b".into(),
                parent: Some("com.example:parent:1.0".into()),
                modules: vec![],
                aggregated: false,
                plugins: vec![],
                profiles: vec!["dev".into()],
                synced: true,
                stale: false,
            },
        ]);

        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let test_src =
            "package com.example;\nclass SubTest { @org.junit.jupiter.api.Test void ok() {} }\n";
        host.open_editor(
            "/repo/service-b/src/test/java/com/example/SubTest.java",
            "java",
            test_src,
            &[(1, 35, 1, 35)],
        );
        let inv = host.invocation();

        // Absolute editor path inside submodule must resolve to `service-b/pom.xml` + inherit parent <skipTests>!
        plugin.run_command("run-test-file", &inv, None).unwrap();
        let req = host.maven_runs().pop().unwrap();
        assert_eq!(req.pom, "service-b/pom.xml");
        assert!(req.goals.iter().any(|g| g == "-DskipTests=false"));

        // Ready with pomXmlText matches `service-b/pom.xml` relative path
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    serde_json::json!({"op":"ready","tabId":"tab-b","pomXmlText":sub_pom})
                        .to_string(),
                ),
                &inv,
            )
            .unwrap();
        assert_eq!(
            plugin.tabs.get("tab-b").map(|t| t.pom_path.as_str()),
            Some("service-b/pom.xml")
        );

        // Jump to Source for inherited guava resolves up to parent `pom.xml`!
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(r#"{"op":"jumpToSource","tabId":"tab-b","groupId":"com.google.guava","artifactId":"guava"}"#.into()),
                &inv,
            )
            .unwrap();
        assert_eq!(host.opened_locations().last().unwrap().0, "pom.xml");

        // Exclude with docVersion emits `applyDocumentEdit` back to WebView instead of bypassing document!
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    serde_json::json!({
                        "op": "exclude",
                        "tabId": "tab-b",
                        "docVersion": 7,
                        "pomXmlText": sub_pom,
                        "groupId": "ch.qos.logback",
                        "artifactId": "logback-classic",
                        "rootDirectGroup": "org.slf4j",
                        "rootDirectArtifact": "slf4j-api"
                    })
                    .to_string(),
                ),
                &inv,
            )
            .unwrap();
        let msgs = host.view_messages();
        let last_msg = &msgs.last().unwrap().1;
        assert!(last_msg.contains(r#""op":"applyDocumentEdit""#));
        assert!(last_msg.contains(r#""version":7"#));

        // moveGoal reorders persisted goals, and changing Settings `goals` supersedes stale storage!
        let before_second = plugin.settings.goals[1].command_line.clone();
        plugin
            .handle(
                VIEW_QUICK_RUN,
                ViewEvent::Message(r#"{"op":"moveGoal","fromIndex":1,"toIndex":0}"#.into()),
                &inv,
            )
            .unwrap();
        assert_eq!(plugin.settings.goals[0].command_line, before_second);

        host.set_setting("goals", r#"[{"commandLine":"verify","name":"verify"}]"#);
        plugin.refresh_settings();
        assert_eq!(plugin.settings.goals.len(), 1);
        assert_eq!(plugin.settings.goals[0].command_line, "verify");
    }

    #[test]
    fn opens_terminal_via_command_and_runs_goals_via_terminal_session() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "build.read",
            "build.run",
            "storage",
            "events",
            "ide.commands",
            "process:mvnd",
        ]);
        host.set_project_root(Some("/repo"));
        let opened_dirs: std::rc::Rc<std::cell::RefCell<Vec<Option<String>>>> =
            std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened_dirs_ref = std::rc::Rc::clone(&opened_dirs);
        host.on_command("terminal.openAt", move |arg| {
            opened_dirs_ref.borrow_mut().push(arg.map(str::to_owned));
            Ok(None)
        });
        host.set_maven_projects(vec![MavenProjectInfo {
            pom: "service-b/pom.xml".into(),
            dir: "service-b".into(),
            group_id: "com.example".into(),
            artifact_id: "service-b".into(),
            version: "1.0".into(),
            packaging: "jar".into(),
            display_name: "service-b".into(),
            parent: None,
            modules: vec![],
            aggregated: false,
            plugins: vec![],
            profiles: vec![],
            synced: true,
            stale: false,
        }]);
        host.select_paths(&["/repo/service-b/pom.xml"]);

        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        plugin.run_command("open-terminal", &inv, None).unwrap();
        assert_eq!(*opened_dirs.borrow(), vec![Some("/repo/service-b".into())]);

        host.set_setting("runInTerminal", "true");
        host.set_setting("terminalCommand", "\"mvnd\"");
        plugin.refresh_settings();
        plugin
            .handle(
                VIEW_QUICK_RUN,
                ViewEvent::Message(
                    r#"{"op":"runGoal","commandLine":"package -DskipTests"}"#.into(),
                ),
                &inv,
            )
            .unwrap();
        assert_eq!(
            host.terminal_cwd("maven-helper:quick-run").as_deref(),
            Some("service-b")
        );
    }

    #[test]
    fn normalizes_terminal_command_to_permitted_executables() {
        assert_eq!(settings::normalize_terminal_command("mvn"), "mvn");
        assert_eq!(settings::normalize_terminal_command("mvnd"), "mvnd");
        assert_eq!(settings::normalize_terminal_command("  MVND "), "mvnd");
        assert_eq!(settings::normalize_terminal_command("./mvnw"), "mvn");
        assert_eq!(settings::normalize_terminal_command(""), "mvn");

        let host = MockHost::install();
        host.set_setting("terminalCommand", "\"./mvnw\"");
        assert_eq!(Settings::load().terminal_command, "mvn");
    }

    #[test]
    fn run_maven_in_terminal_rejects_mvnw_and_accepts_mvn_mvnd() {
        let _host = MockHost::install().with_capabilities(&["process:mvn", "process:mvnd"]);

        let err = run_maven_in_terminal(
            "maven-helper:quick-run",
            "Maven: test",
            "./mvnw",
            &["test".into()],
            "",
        )
        .unwrap_err();
        assert!(matches!(err, Error::Invalid(msg) if msg.contains("mvn") && msg.contains("mvnd")));

        run_maven_in_terminal(
            "maven-helper:quick-run",
            "Maven: test",
            "mvn",
            &["test".into()],
            "",
        )
        .unwrap();
        run_maven_in_terminal(
            "maven-helper:quick-run",
            "Maven: test",
            "mvnd",
            &["test".into()],
            "",
        )
        .unwrap();
    }

    #[test]
    fn supports_custom_pom_dash_xml_files() {
        assert!(is_pom_file_path("pom.xml"));
        assert!(is_pom_file_path("sub/pom.xml"));
        assert!(is_pom_file_path("pom-dev.xml"));
        assert!(is_pom_file_path("sub/pom-prod.xml"));
        assert!(!is_pom_file_path("my-pom.xml"));
        assert!(!is_pom_file_path("pom.xml.bak"));
        assert!(!is_pom_file_path("settings.xml"));
        assert!(!is_pom_file_path("pom-dev.txt"));

        assert_eq!(
            resolve_relative_pom("service/pom-dev.xml", "../pom-parent.xml"),
            "pom-parent.xml"
        );

        assert_eq!(
            with_pom_file_arg("pom.xml", &["clean".into(), "package".into()]),
            vec!["clean", "package"]
        );
        assert_eq!(
            with_pom_file_arg("sub/pom-dev.xml", &["clean".into(), "package".into()]),
            vec!["-f", "pom-dev.xml", "clean", "package"]
        );
        assert_eq!(
            with_pom_file_arg(
                "sub/pom-dev.xml",
                &["-f".into(), "pom-other.xml".into(), "test".into()]
            ),
            vec!["-f", "pom-other.xml", "test"]
        );
        assert_eq!(
            with_pom_file_arg(
                "sub/pom-dev.xml",
                &["--file=pom-other.xml".into(), "test".into()]
            ),
            vec!["--file=pom-other.xml", "test"]
        );
        assert_eq!(
            with_pom_file_arg(
                "sub/pom-dev.xml",
                &["-f=pom-other.xml".into(), "test".into()]
            ),
            vec!["-f=pom-other.xml", "test"]
        );
        assert_eq!(
            with_pom_file_arg("sub/pom-dev.xml", &["-fae".into(), "test".into()]),
            vec!["-f", "pom-dev.xml", "-fae", "test"]
        );

        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "project.write",
            "editor.read",
            "editor.write",
            "build.read",
            "build.run",
            "storage",
            "events",
            "process:mvn",
        ]);
        host.set_project_root(Some("/repo"));

        let base_pom = "\
<project>
  <groupId>com.example</groupId>
  <artifactId>app</artifactId>
  <version>1.0.0</version>
  <dependencies>
    <dependency>
      <groupId>org.apache.commons</groupId>
      <artifactId>commons-lang3</artifactId>
      <version>3.14.0</version>
    </dependency>
  </dependencies>
</project>
";
        let dev_pom = "\
<project>
  <groupId>com.example</groupId>
  <artifactId>app</artifactId>
  <version>1.0.0</version>
  <dependencies>
    <dependency>
      <groupId>org.apache.commons</groupId>
      <artifactId>commons-lang3</artifactId>
      <version>3.14.0</version>
    </dependency>
  </dependencies>
</project>
";
        host.add_file("/repo/pom.xml", base_pom);
        host.add_file("/repo/pom-dev.xml", dev_pom);
        host.set_maven_projects(vec![MavenProjectInfo {
            pom: "pom.xml".into(),
            dir: String::new(),
            group_id: "com.example".into(),
            artifact_id: "app".into(),
            version: "1.0.0".into(),
            packaging: "jar".into(),
            display_name: "app".into(),
            parent: None,
            modules: vec![],
            aggregated: true,
            plugins: vec![],
            profiles: vec![],
            synced: true,
            stale: false,
        }]);
        host.set_maven_dependencies(
            "pom.xml",
            vec![
                dep("com.example", "app", "1.0.0", "", None),
                dep(
                    "org.apache.commons",
                    "commons-lang3",
                    "3.14.0",
                    "compile",
                    Some(0),
                ),
            ],
        );

        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        host.open_editor("/repo/pom-dev.xml", "xml", dev_pom, &[(0, 0, 0, 0)]);
        let inv = host.invocation();

        // open-dependency-analyzer opens pom-dev.xml
        plugin
            .run_command("open-dependency-analyzer", &inv, None)
            .unwrap();
        assert_eq!(host.opened_locations().last().unwrap().0, "pom-dev.xml");

        // ready with pomXmlText resolves to pom-dev.xml (not pom.xml) & shows static direct dependencies
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    serde_json::json!({"op":"ready","tabId":"tab-dev","pomXmlText":dev_pom})
                        .to_string(),
                ),
                &inv,
            )
            .unwrap();
        assert_eq!(
            plugin.tabs.get("tab-dev").map(|t| t.pom_path.as_str()),
            Some("pom-dev.xml")
        );
        plugin.ui_state.view_mode = AnalyzerViewMode::List;
        let snap = plugin.build_analyzer_snapshot("tab-dev", "pom-dev.xml", &inv);
        assert_eq!(snap.pom_path, "pom-dev.xml");
        assert!(!snap.synced);
        assert_eq!(snap.counts.list_count, 1);
        assert!(
            snap.items
                .iter()
                .any(|n| n.group_id == "org.apache.commons" && n.artifact_id == "commons-lang3")
        );

        // FileSaved for pom-dev.xml marks it stale
        plugin.handle_events(&[Event::FileSaved("/repo/pom-dev.xml".into())], &inv);
        assert!(plugin.stale_poms.contains("pom-dev.xml"));

        // Quick Run (runInTerminal = false) sends MavenRunRequest using synced pom "pom.xml" + ["-f", "pom-dev.xml", "clean", "package"]
        plugin
            .handle(
                VIEW_QUICK_RUN,
                ViewEvent::Message(r#"{"op":"runGoal","commandLine":"clean package"}"#.into()),
                &inv,
            )
            .unwrap();
        let req = host.maven_runs().pop().unwrap();
        assert_eq!(req.pom, "pom.xml");
        assert_eq!(req.goals, vec!["-f", "pom-dev.xml", "clean", "package"]);

        // Quick Run (runInTerminal = true) opens terminal with mvn -f pom-dev.xml clean package
        host.set_setting("runInTerminal", "true");
        host.set_setting("terminalCommand", "\"mvn\"");
        plugin.refresh_settings();
        plugin
            .handle(
                VIEW_QUICK_RUN,
                ViewEvent::Message(r#"{"op":"runGoal","commandLine":"clean package"}"#.into()),
                &inv,
            )
            .unwrap();
        assert_eq!(
            host.terminal_cwd("maven-helper:quick-run").as_deref(),
            Some("")
        );

        // removeDependency edits pom-dev.xml without touching pom.xml
        host.select_paths(&["/repo/pom-dev.xml"]);
        let inv_no_ed = {
            host.open_editor(
                "/repo/Other.java",
                "java",
                "class Other {}",
                &[(0, 0, 0, 0)],
            );
            host.invocation()
        };
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    r#"{"op":"removeDependency","tabId":"tab-dev","pomPath":"pom-dev.xml","groupId":"org.apache.commons","artifactId":"commons-lang3"}"#.into(),
                ),
                &inv_no_ed,
            )
            .unwrap();
        let updated_dev = inv_no_ed
            .project()
            .unwrap()
            .read_file("/repo/pom-dev.xml")
            .unwrap();
        let untouched_base = inv_no_ed
            .project()
            .unwrap()
            .read_file("/repo/pom.xml")
            .unwrap();
        assert!(!updated_dev.contains("commons-lang3"));
        assert!(untouched_base.contains("commons-lang3"));
    }

    #[test]
    fn api_123_dependency_analyzer_webtab_and_ask_agent() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "project.write",
            "editor.read",
            "editor.write",
            "build.read",
            "build.run",
            "storage",
            "events",
            "clipboard",
        ]);
        host.set_project_root(Some("/repo"));
        host.add_file(
            "/repo/pom.xml",
            "<project><modelVersion>4.0.0</modelVersion><groupId>com.acme</groupId><artifactId>demo</artifactId><version>1.0.0</version></project>",
        );
        host.select_paths(&["/repo/pom.xml"]);
        let inv = host.invocation();
        let mut plugin = MavenHelperPlugin::default();

        // 1. Open analyzer in editor WebTab and roundtrip ready/tab-closed
        plugin
            .run_command("open-dependency-analyzer-tab", &inv, None)
            .unwrap();
        assert!(plugin.open_web_tabs.contains_key("pom.xml"));

        plugin
            .handle(
                VIEW_ANALYZER_TAB,
                ViewEvent::from_tab_message(
                    "pom.xml",
                    r#"{"op":"ready","tabId":"tab-wt","pomPath":"pom.xml"}"#,
                ),
                &inv,
            )
            .unwrap();

        // 2. askAgentResolveConflict runs cleanly (or copies fallback prompt to clipboard in mock)
        plugin
            .handle(
                VIEW_ANALYZER_TAB,
                ViewEvent::from_tab_message(
                    "pom.xml",
                    r#"{"op":"askAgentResolveConflict","tabId":"tab-wt","pomPath":"pom.xml","groupId":"com.google.guava","artifactId":"guava","version":"31.1-jre"}"#,
                ),
                &inv,
            )
            .unwrap();

        plugin
            .handle(
                VIEW_ANALYZER_TAB,
                ViewEvent::from_tab_closed("pom.xml"),
                &inv,
            )
            .unwrap();
        assert!(!plugin.open_web_tabs.contains_key("pom.xml"));
    }

    #[test]
    fn unlinked_alternate_pom_gates_builtin_runner_and_works_in_terminal_mode() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "build.read",
            "build.run",
            "storage",
            "events",
            "process:mvn",
        ]);
        host.set_project_root(Some("/repo"));
        let root_pom = "<project><groupId>com.example</groupId><artifactId>root</artifactId><version>1.0.0</version></project>";
        let dev_pom = "<project><groupId>com.example</groupId><artifactId>app</artifactId><version>1.0.0</version></project>";
        host.add_file("/repo/pom.xml", root_pom);
        host.add_file("/repo/apps/pom-dev.xml", dev_pom);
        host.set_maven_projects(vec![MavenProjectInfo {
            pom: "pom.xml".into(),
            dir: String::new(),
            group_id: "com.example".into(),
            artifact_id: "root".into(),
            version: "1.0.0".into(),
            packaging: "pom".into(),
            display_name: "root".into(),
            parent: None,
            modules: vec![],
            aggregated: true,
            plugins: vec![],
            profiles: vec![],
            synced: true,
            stale: false,
        }]);
        host.open_editor("/repo/apps/pom-dev.xml", "xml", dev_pom, &[(0, 0, 0, 0)]);

        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        let payload = plugin.build_quick_run_payload(VIEW_QUICK_RUN, &inv);
        assert_eq!(payload["hasLinkedModel"], json!(false));
        assert_eq!(payload["modulePom"], json!("apps/pom-dev.xml"));
        assert_eq!(payload["moduleDir"], json!("apps"));

        let err = plugin
            .handle(
                VIEW_QUICK_RUN,
                ViewEvent::Message(r#"{"op":"runGoal","commandLine":"validate"}"#.into()),
                &inv,
            )
            .unwrap_err();
        assert!(
            matches!(err, Error::Failed(msg) if msg.contains("integrated terminal") && msg.contains("linked"))
        );
        assert!(host.maven_runs().is_empty());

        host.set_setting("runInTerminal", "true");
        host.set_setting("terminalCommand", "\"mvn\"");
        plugin.refresh_settings();

        plugin
            .handle(
                VIEW_QUICK_RUN,
                ViewEvent::Message(r#"{"op":"runGoal","commandLine":"validate","debug":false,"saveConfiguration":false}"#.into()),
                &inv,
            )
            .unwrap();
        assert_eq!(
            host.terminal_cwd("maven-helper:quick-run").as_deref(),
            Some("apps")
        );
        assert!(host.maven_runs().is_empty());

        let dbg_err = plugin
            .handle(
                VIEW_QUICK_RUN,
                ViewEvent::Message(
                    r#"{"op":"runGoal","commandLine":"validate","debug":true}"#.into(),
                ),
                &inv,
            )
            .unwrap_err();
        assert!(matches!(dbg_err, Error::Failed(_)));
        assert!(host.maven_runs().is_empty());

        let cfg_err = plugin
            .handle(
                VIEW_QUICK_RUN,
                ViewEvent::Message(
                    r#"{"op":"runGoal","commandLine":"validate","saveConfiguration":true}"#.into(),
                ),
                &inv,
            )
            .unwrap_err();
        assert!(matches!(cfg_err, Error::Failed(_)));
        assert!(host.maven_runs().is_empty());
    }

    #[test]
    fn api_124_analyzer_web_tab_displays_and_clears_conflict_badge() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "build.read",
            "build.run",
            "storage",
            "events",
        ]);
        host.set_project_root(Some("/repo"));
        host.set_maven_projects(vec![MavenProjectInfo {
            pom: "pom.xml".into(),
            dir: String::new(),
            group_id: "com.example".into(),
            artifact_id: "demo".into(),
            version: "1.0.0".into(),
            packaging: "jar".into(),
            display_name: "demo".into(),
            parent: None,
            modules: vec![],
            aggregated: false,
            plugins: vec![],
            profiles: vec![],
            synced: true,
            stale: false,
        }]);
        host.set_maven_dependencies(
            "pom.xml",
            vec![
                MavenDependencyNode {
                    group: "com.example".into(),
                    artifact: "demo".into(),
                    version: "1.0.0".into(),
                    kind: "jar".into(),
                    classifier: None,
                    scope: "compile".into(),
                    optional: false,
                    status: DependencyStatus::Resolved,
                    requested_version: None,
                    size_bytes: None,
                    parent: None,
                },
                MavenDependencyNode {
                    group: "com.google.guava".into(),
                    artifact: "guava".into(),
                    version: "32.1.3-jre".into(),
                    kind: "jar".into(),
                    classifier: None,
                    scope: "compile".into(),
                    optional: false,
                    status: DependencyStatus::Resolved,
                    requested_version: None,
                    size_bytes: None,
                    parent: Some(0),
                },
                MavenDependencyNode {
                    group: "com.google.guava".into(),
                    artifact: "guava".into(),
                    version: "31.1-jre".into(),
                    kind: "jar".into(),
                    classifier: None,
                    scope: "compile".into(),
                    optional: false,
                    status: DependencyStatus::OmittedForConflict,
                    requested_version: Some("31.1-jre".into()),
                    size_bytes: None,
                    parent: Some(0),
                },
            ],
        );

        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        plugin
            .run_command("open-dependency-analyzer-tab", &inv, None)
            .unwrap();
        assert_eq!(
            host.web_tab_badge_texts()
                .get(&(VIEW_ANALYZER_TAB.to_owned(), "pom.xml".to_owned()))
                .map(String::as_str),
            Some("1")
        );

        // Clearing conflict nodes clears the WebTab pill badge.
        host.set_maven_dependencies(
            "pom.xml",
            vec![
                MavenDependencyNode {
                    group: "com.example".into(),
                    artifact: "demo".into(),
                    version: "1.0.0".into(),
                    kind: "jar".into(),
                    classifier: None,
                    scope: "compile".into(),
                    optional: false,
                    status: DependencyStatus::Resolved,
                    requested_version: None,
                    size_bytes: None,
                    parent: None,
                },
                MavenDependencyNode {
                    group: "com.google.guava".into(),
                    artifact: "guava".into(),
                    version: "32.1.3-jre".into(),
                    kind: "jar".into(),
                    classifier: None,
                    scope: "compile".into(),
                    optional: false,
                    status: DependencyStatus::Resolved,
                    requested_version: None,
                    size_bytes: None,
                    parent: Some(0),
                },
            ],
        );
        plugin.push_analyzer_snapshot("tab-wt", "pom.xml", &inv);
        assert!(
            !host
                .web_tab_badge_texts()
                .contains_key(&(VIEW_ANALYZER_TAB.to_owned(), "pom.xml".to_owned()))
        );

        // Transient analyzer tree state survives view moves and restores selectedKey before snapshot push.
        plugin
            .handle(
                VIEW_ANALYZER_TAB,
                ViewEvent::from_tab_message(
                    "pom.xml",
                    r#"{"op":"state","tabId":"tab-wt","pomPath":"pom.xml","state":{"version":1,"selectedLeftId":"n1","selectedKey":"com.google.guava:guava","leftExpanded":["n1"]}}"#,
                ),
                &inv,
            )
            .unwrap();
        let mut restored_plugin = MavenHelperPlugin::default();
        restored_plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        restored_plugin.transient_view_states = plugin.transient_view_states.clone();
        host.set_maven_dependencies(
            "pom.xml",
            vec![
                MavenDependencyNode {
                    group: "com.example".into(),
                    artifact: "demo".into(),
                    version: "1.0.0".into(),
                    kind: "jar".into(),
                    classifier: None,
                    scope: "compile".into(),
                    optional: false,
                    status: DependencyStatus::Resolved,
                    requested_version: None,
                    size_bytes: None,
                    parent: None,
                },
                MavenDependencyNode {
                    group: "com.google.guava".into(),
                    artifact: "guava".into(),
                    version: "32.1.3-jre".into(),
                    kind: "jar".into(),
                    classifier: None,
                    scope: "compile".into(),
                    optional: false,
                    status: DependencyStatus::OmittedForConflict,
                    requested_version: Some("31.1-jre".into()),
                    size_bytes: None,
                    parent: Some(0),
                },
            ],
        );
        restored_plugin
            .handle(
                VIEW_ANALYZER_TAB,
                ViewEvent::from_tab_message(
                    "pom.xml",
                    r#"{"op":"ready","tabId":"tab-restored","pomPath":"pom.xml"}"#,
                ),
                &inv,
            )
            .unwrap();
        assert!(host.tab_messages().iter().any(|(v, k, m)| {
            v == VIEW_ANALYZER_TAB
                && k == "pom.xml"
                && m.contains(r#""op":"snapshot""#)
                && m.contains("tab-restored")
                && m.contains(r#""selectedKey":"com.google.guava:guava""#)
        }));
        assert!(host.tab_messages().iter().any(|(v, k, m)| {
            v == VIEW_ANALYZER_TAB
                && k == "pom.xml"
                && m.contains(r#""op":"restore""#)
                && m.contains("selectedLeftId")
        }));
        assert_eq!(
            host.web_tab_badge_texts()
                .get(&(VIEW_ANALYZER_TAB.to_owned(), "pom.xml".to_owned()))
                .map(String::as_str),
            Some("1")
        );

        restored_plugin.sync_analyzer_tab_badge("pom.xml", 12_345);
        assert_eq!(
            host.web_tab_badge_texts()
                .get(&(VIEW_ANALYZER_TAB.to_owned(), "pom.xml".to_owned()))
                .map(String::as_str),
            Some("99+")
        );

        plugin.handle_events(&[Event::ProjectClosed("/repo".into())], &inv);
        assert!(plugin.transient_view_states.is_empty());
    }

    #[test]
    fn editor_title_pom_context_tracks_focused_and_closed_editors() {
        let host = MockHost::install();
        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        plugin.handle_events(&[Event::EditorFocused(Some("/repo/pom.xml".into()))], &inv);
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(true))
        );

        plugin.handle_events(
            &[Event::EditorFocused(Some("/repo/src/App.java".into()))],
            &inv,
        );
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(false))
        );

        plugin.handle_events(
            &[Event::EditorFocused(Some("/repo/pom-dev.xml".into()))],
            &inv,
        );
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(true))
        );

        plugin.handle_events(
            &[Event::EditorFocused(Some("/repo/UserMapper.xml".into()))],
            &inv,
        );
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(false))
        );

        plugin.handle_events(&[Event::FileOpened("/repo/sub/pom.xml".into())], &inv);
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(true))
        );

        plugin.handle_events(&[Event::EditorFocused(None)], &inv);
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(false))
        );

        plugin.handle_events(&[Event::FileOpened("/repo/pom.xml".into())], &inv);
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(true))
        );

        host.set_project_root(None);
        plugin.handle_events(&[Event::ProjectClosed("/repo".into())], &inv);
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(false))
        );
    }

    #[test]
    fn pom_context_syncs_from_focused_editor_and_survives_reload() {
        let host = MockHost::install();
        host.open_editor("/repo/pom.xml", "xml", "<project/>", &[]);
        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        // No focus event: the window's focused editor puts the key in place on any invocation.
        plugin.run_command("open-settings", &inv, None).unwrap();
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(true))
        );

        // A reload drops the host's context keys; activating restores the last value.
        openidea_plugin::host::remove_context("isPom");
        assert!(host.context_keys().get("isPom").is_none());
        let mut reloaded = MavenHelperPlugin::default();
        reloaded
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(true))
        );

        // Publishing isn't deduped locally: a window's key can be out of step with the last value.
        openidea_plugin::host::remove_context("isPom");
        reloaded.run_command("open-settings", &inv, None).unwrap();
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(true))
        );

        // A non-pom focused editor turns it off.
        host.open_editor("/repo/src/App.java", "java", "class App {}", &[]);
        reloaded.run_command("open-settings", &inv, None).unwrap();
        assert_eq!(
            host.context_keys().get("isPom"),
            Some(&openidea_plugin::ContextValue::Flag(false))
        );
    }

    #[test]
    fn reimport_uses_background_task_and_deep_sizes_are_lazy_and_accurate() {
        let host = MockHost::install();
        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        plugin.run_command("reimport", &inv, None).unwrap();
        let tasks = host.tasks();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].title, "Reloading Maven projects...");
        assert_eq!(tasks[0].detached_id.as_deref(), Some(REIMPORT_TASK_ID));
        assert!(!tasks[0].ended);

        plugin.handle_events(
            &[Event::Other {
                kind: "build-synced".into(),
                data: r#"{"tool":"maven","ok":true}"#.into(),
            }],
            &inv,
        );
        assert!(host.tasks()[0].ended);

        let nodes = vec![
            MavenDependencyNode {
                group: "com.example".into(),
                artifact: "app".into(),
                version: "1.0.0".into(),
                kind: "pom".into(),
                classifier: None,
                scope: String::new(),
                optional: false,
                status: DependencyStatus::Resolved,
                requested_version: None,
                size_bytes: None,
                parent: None,
            },
            MavenDependencyNode {
                group: "org.a".into(),
                artifact: "lib-a".into(),
                version: "1.0.0".into(),
                kind: "jar".into(),
                classifier: None,
                scope: "compile".into(),
                optional: false,
                status: DependencyStatus::Resolved,
                requested_version: None,
                size_bytes: Some(100),
                parent: Some(0),
            },
            MavenDependencyNode {
                group: "org.shared".into(),
                artifact: "common".into(),
                version: "2.0.0".into(),
                kind: "jar".into(),
                classifier: None,
                scope: "compile".into(),
                optional: false,
                status: DependencyStatus::Resolved,
                requested_version: None,
                size_bytes: Some(50),
                parent: Some(1),
            },
            MavenDependencyNode {
                group: "org.shared".into(),
                artifact: "common".into(),
                version: "2.0.0".into(),
                kind: "jar".into(),
                classifier: None,
                scope: "compile".into(),
                optional: false,
                status: DependencyStatus::Resolved,
                requested_version: None,
                size_bytes: Some(50),
                parent: Some(0),
            },
            MavenDependencyNode {
                group: "org.shared".into(),
                artifact: "common".into(),
                version: "1.0.0".into(),
                kind: "jar".into(),
                classifier: None,
                scope: "compile".into(),
                optional: false,
                status: DependencyStatus::OmittedForConflict,
                requested_version: Some("1.0.0".into()),
                size_bytes: Some(40),
                parent: Some(1),
            },
        ];

        let mut state_no_size = AnalyzerUiState {
            view_mode: AnalyzerViewMode::List,
            show_size: false,
            ..AnalyzerUiState::default()
        };
        let settings_default = Settings::default();
        let snap_lazy = analyzer::build_snapshot(
            "t1",
            "pom.xml",
            "app",
            &nodes,
            true,
            false,
            &state_no_size,
            &settings_default,
            None,
            i18n::strings(false),
        );
        assert!(snap_lazy.items.iter().all(|i| i.deep_size.is_none()));

        state_no_size.show_size = true;
        let snap_sized = analyzer::build_snapshot(
            "t1",
            "pom.xml",
            "app",
            &nodes,
            true,
            false,
            &state_no_size,
            &settings_default,
            None,
            i18n::strings(false),
        );
        let lib_a = snap_sized
            .items
            .iter()
            .find(|i| i.artifact_id == "lib-a")
            .unwrap();
        assert_eq!(lib_a.direct_size, Some(100));
        // Deduplicated common (50) + lib-a (100); OmittedForConflict (40) is excluded.
        assert_eq!(lib_a.deep_size, Some(150));
    }

    #[test]
    fn multi_pom_workspace_uses_abs_path_refreshes_on_reimport_and_reports_unlinked_reasons() {
        let host = MockHost::install();
        host.set_project_root(Some("/ws"));
        let root_pom = "<project><groupId>com.ws</groupId><artifactId>app</artifactId><version>1.0.0</version><dependencies><dependency><groupId>org.a</groupId><artifactId>lib-a</artifactId><version>1.0.0</version></dependency></dependencies></project>";
        let alt_pom = "<project><groupId>com.ws</groupId><artifactId>app</artifactId><version>1.0.0</version><dependencies><dependency><groupId>org.alt</groupId><artifactId>alt-only</artifactId><version>2.0.0</version></dependency></dependencies></project>";
        let extra_pom = "<project><groupId>com.ws</groupId><artifactId>extra</artifactId><version>1.0.0</version><dependencies><dependency><groupId>org.extra</groupId><artifactId>extra-dep</artifactId><version>1.0.0</version></dependency></dependencies></project>";
        let svc_b_pom = "<project><groupId>com.ws</groupId><artifactId>svc-b</artifactId><version>1.0.0</version></project>";
        host.add_file("/ws/pom.xml", root_pom);
        host.add_file("/ws/pom-dev.xml", alt_pom);
        host.add_file("/ws/extra/pom.xml", extra_pom);
        host.add_file("/ws/svc-b/pom.xml", svc_b_pom);

        let proj_root = MavenProjectInfo {
            pom: "pom.xml".into(),
            dir: ".".into(),
            group_id: "com.ws".into(),
            artifact_id: "app".into(),
            version: "1.0.0".into(),
            packaging: "jar".into(),
            display_name: "app".into(),
            parent: None,
            modules: vec![],
            aggregated: false,
            plugins: vec![],
            profiles: vec![],
            synced: true,
            stale: false,
        };
        let proj_svc_b = MavenProjectInfo {
            pom: "pom.xml".into(),
            dir: "/ws/svc-b".into(),
            group_id: "com.ws".into(),
            artifact_id: "svc-b".into(),
            version: "1.0.0".into(),
            packaging: "jar".into(),
            display_name: "svc-b".into(),
            parent: None,
            modules: vec![],
            aggregated: false,
            plugins: vec![],
            profiles: vec![],
            synced: true,
            stale: false,
        };
        host.set_maven_projects(vec![proj_root, proj_svc_b]);
        host.set_maven_dependencies(
            "pom.xml",
            vec![MavenDependencyNode {
                group: "com.ws".into(),
                artifact: "app".into(),
                version: "1.0.0".into(),
                kind: "jar".into(),
                classifier: None,
                scope: String::new(),
                optional: false,
                status: DependencyStatus::Resolved,
                requested_version: None,
                size_bytes: None,
                parent: None,
            }],
        );
        host.set_maven_dependencies(
            "/ws/svc-b/pom.xml",
            vec![
                MavenDependencyNode {
                    group: "com.ws".into(),
                    artifact: "svc-b".into(),
                    version: "1.0.0".into(),
                    kind: "jar".into(),
                    classifier: None,
                    scope: String::new(),
                    optional: false,
                    status: DependencyStatus::Resolved,
                    requested_version: None,
                    size_bytes: None,
                    parent: None,
                },
                MavenDependencyNode {
                    group: "org.b".into(),
                    artifact: "transitive-b".into(),
                    version: "3.1.0".into(),
                    kind: "jar".into(),
                    classifier: None,
                    scope: "compile".into(),
                    optional: false,
                    status: DependencyStatus::Resolved,
                    requested_version: None,
                    size_bytes: Some(2048),
                    parent: Some(0),
                },
            ],
        );

        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        // 1. Multi-root workspace member (`svc-b/pom.xml`) resolves via `pom_abs` even when
        //    `maven_projects` reports `pom = "pom.xml"`.
        plugin.ui_state.view_mode = AnalyzerViewMode::List;
        let snap_svc_b = plugin.build_analyzer_snapshot("t-b", "/ws/svc-b/pom.xml", &inv);
        assert!(snap_svc_b.synced);
        assert_eq!(snap_svc_b.unsynced_reason, None);
        assert_eq!(snap_svc_b.project_name, "svc-b");
        assert_eq!(snap_svc_b.items.len(), 1);
        assert_eq!(snap_svc_b.items[0].artifact_id, "transitive-b");

        // 2. Unlinked standard POM vs unlinked alternate `pom-*.xml` report accurate reasons.
        let snap_unlinked = plugin.build_analyzer_snapshot("t-extra", "extra/pom.xml", &inv);
        assert!(!snap_unlinked.synced);
        assert_eq!(
            snap_unlinked.unsynced_reason.as_deref(),
            Some("unlinkedPom")
        );

        let snap_alt = plugin.build_analyzer_snapshot("t-alt", "pom-dev.xml", &inv);
        assert!(!snap_alt.synced);
        assert_eq!(
            snap_alt.unsynced_reason.as_deref(),
            Some("unlinkedAlternatePom")
        );

        // 3. `resolve_pom_from_text` with `pom_file_name = "pom-dev.xml"` resolves `pom-dev.xml`
        //    instead of falling back to `pom.xml` with identical `<artifactId>`.
        let resolved_alt = plugin.resolve_pom_from_text(alt_pom, "pom-dev.xml", &inv);
        assert_eq!(resolved_alt.as_deref(), Some("pom-dev.xml"));

        // 4. Clicking `reimport` triggers reload AND immediately pushes a fresh snapshot for open tabs.
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    serde_json::json!({"op": "ready", "tabId": "t-b", "pomPath": "/ws/svc-b/pom.xml"})
                        .to_string(),
                ),
                &inv,
            )
            .unwrap();
        let before = host.view_messages().len();
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    serde_json::json!({"op": "reimport", "tabId": "t-b", "pomPath": "/ws/svc-b/pom.xml"})
                        .to_string(),
                ),
                &inv,
            )
            .unwrap();
        let after_msgs = host.view_messages();
        assert!(after_msgs.len() > before);
        assert!(after_msgs[before..].iter().any(|(v, m)| v == VIEW_ANALYZER
            && m.contains("\"op\":\"snapshot\"")
            && m.contains("\"tabId\":\"t-b\"")
            && m.contains("\"synced\":true")));
    }

    #[test]
    fn ask_agent_uses_configured_or_default_provider_and_handles_denied() {
        let pom_xml = "<project><groupId>com.acme</groupId><artifactId>demo</artifactId><version>1.0.0</version></project>";
        let msg = r#"{"op":"askAgentResolveConflict","tabId":"t1","pomPath":"pom.xml","groupId":"com.google.guava","artifactId":"guava","version":"31.1-jre"}"#;

        // 1. With `agents` granted, default uses "claude", and `agentProvider` setting overrides it.
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "build.read",
            "clipboard",
            "agents",
        ]);
        host.set_project_root(Some("/repo"));
        host.add_file("/repo/pom.xml", pom_xml);
        let inv = host.invocation();
        let mut plugin = MavenHelperPlugin::default();

        plugin
            .handle(VIEW_ANALYZER, ViewEvent::Message(msg.into()), &inv)
            .unwrap();
        let tasks = host.agent_tasks();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].provider, "claude");
        assert!(tasks[0].prompt.contains("com.google.guava:guava:31.1-jre"));

        host.set_setting("agentProvider", "\"codex\"");
        plugin
            .handle(VIEW_ANALYZER, ViewEvent::Message(msg.into()), &inv)
            .unwrap();
        let tasks = host.agent_tasks();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[1].provider, "codex");

        // 2. Without `agents` capability, does not create a task and falls back to clipboard cleanly.
        let host_denied =
            MockHost::install().with_capabilities(&["project.read", "build.read", "clipboard"]);
        host_denied.set_project_root(Some("/repo"));
        host_denied.add_file("/repo/pom.xml", pom_xml);
        let inv_denied = host_denied.invocation();
        let mut plugin_denied = MavenHelperPlugin::default();
        plugin_denied
            .handle(VIEW_ANALYZER, ViewEvent::Message(msg.into()), &inv_denied)
            .unwrap();
        assert!(host_denied.agent_tasks().is_empty());
        assert!(
            host_denied
                .clipboard()
                .as_deref()
                .is_some_and(|c| c.contains("com.google.guava:guava:31.1-jre"))
        );
    }

    #[test]
    fn appearance_drives_default_settings_colors_and_preserves_custom_overrides() {
        let host = MockHost::install();

        // Light theme (default in MockHost) gets high-contrast light colors.
        host.set_appearance(Appearance::Light);
        let light = Settings::load();
        assert_eq!(light.conflict_color, settings::LIGHT_CONFLICT_COLOR);
        assert_eq!(light.search_background_color, settings::LIGHT_SEARCH_BG_COLOR);

        // Dark theme gets dark-friendly defaults.
        host.set_appearance(Appearance::Dark);
        let dark = Settings::load();
        assert_eq!(dark.conflict_color, settings::DARK_CONFLICT_COLOR);
        assert_eq!(dark.search_background_color, settings::DARK_SEARCH_BG_COLOR);
        assert_ne!(light.conflict_color, dark.conflict_color);
        assert_ne!(light.search_background_color, dark.search_background_color);

        // Explicit user customizations override appearance defaults in both themes.
        host.set_setting("conflictColor", "\"#112233\"");
        host.set_setting("searchBackgroundColor", "\"#445566\"");
        host.set_appearance(Appearance::Light);
        let custom = Settings::load();
        assert_eq!(custom.conflict_color, "#112233");
        assert_eq!(custom.search_background_color, "#445566");
    }

    #[test]
    fn problems_changed_paths_refreshes_incrementally_for_poms_and_full() {
        let host = MockHost::install();
        host.set_project_root(Some("/repo"));
        let pom_a = "<project><groupId>com.acme</groupId><artifactId>mod-a</artifactId><version>1.0</version></project>";
        let pom_b = "<project><groupId>com.acme</groupId><artifactId>mod-b</artifactId><version>1.0</version></project>";
        host.add_file("/repo/mod-a/pom.xml", pom_a);
        host.add_file("/repo/mod-b/pom.xml", pom_b);

        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        // Open two analyzer tabs for different modules.
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    r#"{"op":"ready","tabId":"tab-a","pomPath":"mod-a/pom.xml"}"#.into(),
                ),
                &inv,
            )
            .unwrap();
        plugin
            .handle(
                VIEW_ANALYZER,
                ViewEvent::Message(
                    r#"{"op":"ready","tabId":"tab-b","pomPath":"mod-b/pom.xml"}"#.into(),
                ),
                &inv,
            )
            .unwrap();

        // 1. Non-POM paths with full=false must NOT trigger any snapshot refresh.
        let before_non_pom = host.view_messages().len();
        plugin.handle_events(
            &[Event::ProblemsChangedPaths(ProblemsChangedPaths {
                paths: vec![
                    "/repo/mod-a/src/main/java/App.java".into(),
                    "README.md".into(),
                ],
                full: false,
            })],
            &inv,
        );
        assert_eq!(host.view_messages().len(), before_non_pom);

        // 2. A changed pom.xml path with full=false refreshes ONLY that module's analyzer tab.
        let before_pom = host.view_messages().len();
        plugin.handle_events(
            &[Event::ProblemsChangedPaths(ProblemsChangedPaths {
                paths: vec!["/repo/mod-a/pom.xml".into()],
                full: false,
            })],
            &inv,
        );
        let after_pom = host.view_messages();
        let delta = &after_pom[before_pom..];
        assert_eq!(delta.len(), 1);
        assert!(delta[0].1.contains("\"tabId\":\"tab-a\""));
        assert!(!delta[0].1.contains("\"tabId\":\"tab-b\""));

        // 3. full=true refreshes ALL open analyzer tabs.
        let before_full = host.view_messages().len();
        plugin.handle_events(
            &[Event::ProblemsChangedPaths(ProblemsChangedPaths {
                paths: vec![],
                full: true,
            })],
            &inv,
        );
        let after_full = host.view_messages();
        let full_delta = &after_full[before_full..];
        assert_eq!(full_delta.len(), 2);
        assert!(full_delta.iter().any(|(_, m)| m.contains("\"tabId\":\"tab-a\"")));
        assert!(full_delta.iter().any(|(_, m)| m.contains("\"tabId\":\"tab-b\"")));
    }

    #[test]
    fn call_budget_and_detached_task_cancellation_are_handled_cleanly() {
        let host = MockHost::install();
        host.set_project_root(Some("/repo"));
        host.add_file(
            "/repo/pom.xml",
            "<project><groupId>com.acme</groupId><artifactId>demo</artifactId><version>1.0</version></project>",
        );
        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        // 1. Tight call budget skips reimport cleanly without starting a task or calling reload_maven.
        host.set_call_budget(Some(50), 5000);
        assert!(plugin.run_command("reimport", &inv, None).is_err());
        assert_eq!(host.maven_reloads(), 0);
        assert!(host.tasks().is_empty());

        // 2. Tight call budget in analyzer skips expensive deep-size DFS while still returning a snapshot.
        let nodes = vec![
            dep("com.acme", "demo", "1.0", "", None),
            dep("org.a", "lib-a", "1.0", "compile", Some(0)),
        ];
        let state = AnalyzerUiState {
            view_mode: AnalyzerViewMode::List,
            show_size: true,
            ..Default::default()
        };
        let settings = Settings::default();
        let low_budget = host::call_budget();
        let snap_low = analyzer::build_snapshot_with_budget(
            "t1",
            "pom.xml",
            "demo",
            &nodes,
            true,
            false,
            &state,
            &settings,
            None,
            i18n::strings(false),
            Some(low_budget),
        );
        assert!(snap_low.items[0].deep_size.is_none());

        // 3. Sufficient budget starts detached task; `task-cancelled` ends it cleanly.
        host.set_call_budget(None, 5000);
        plugin.run_command("reimport", &inv, None).unwrap();
        assert_eq!(host.maven_reloads(), 1);
        assert_eq!(host.tasks().len(), 1);
        assert_eq!(
            host.tasks()[0].detached_id.as_deref(),
            Some(REIMPORT_TASK_ID)
        );
        assert!(!host.tasks()[0].ended);

        plugin.handle_events(
            &[Event::Other {
                kind: "task-cancelled".into(),
                data: serde_json::to_string(REIMPORT_TASK_ID).unwrap(),
            }],
            &inv,
        );
        assert!(host.tasks()[0].ended);
        assert!(plugin.reimport_cancelled);
        assert!(plugin.reimport_task.is_none());
    }

    #[test]
    fn open_dependency_analyzer_falls_back_to_web_tab_when_host_rejects_custom_editor_reveal() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "build.read",
            "storage",
            "events",
        ]);
        host.set_project_root(Some("/repo"));
        let pom_xml = "<project><groupId>com.acme</groupId><artifactId>demo</artifactId><version>1.0</version></project>";
        host.add_file("/repo/pom.xml", pom_xml);
        host.open_editor("/repo/pom.xml", "xml", pom_xml, &[(0, 0, 0, 0)]);

        let mut plugin = MavenHelperPlugin::default();
        plugin
            .activate(&host.context("ruyimg.maven-helper"))
            .unwrap();
        let inv = host.invocation();

        // Simulate OpenIDEA host rejecting `views.reveal("dependency-analyzer")` because it is
        // declared under `[[contributes.customEditors]]` rather than `[[contributes.views]]`.
        plugin
            .open_dependency_analyzer_with_reveal("pom.xml", &inv, |view| {
                Err(Error::NotFound(format!(
                    "the plugin declares no view \"{view}\""
                )))
            })
            .unwrap();

        assert_eq!(host.opened_locations().last().unwrap().0, "pom.xml");
        assert!(
            plugin.open_web_tabs.contains_key("pom.xml"),
            "fallback should open dependency-analyzer-tab WebTab"
        );

        // Tight call budget skips eager snapshot in open_analyzer_web_tab without failing.
        host.set_call_budget(Some(200), 5000);
        plugin.open_web_tabs.clear();
        plugin
            .open_dependency_analyzer_with_reveal("pom.xml", &inv, |_| {
                Err(Error::NotFound(
                    "the plugin declares no view \"dependency-analyzer\"".into(),
                ))
            })
            .unwrap();
        assert!(plugin.open_web_tabs.contains_key("pom.xml"));
    }
}
