use crate::i18n::UiStrings;
use crate::pom_xml::parse_static_dependencies;
use crate::settings::{AnalyzerUiState, AnalyzerViewMode, ListSortMode, Settings};
use openidea_plugin::{CallBudget, DependencyStatus, MavenDependencyNode};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const MIN_DEEP_SIZE_BUDGET_MS: u32 = 250;

pub fn has_call_budget(budget: CallBudget, min_ms: u32) -> bool {
    budget.interrupt_ms >= min_ms && budget.answer_ms.is_none_or(|ms| ms >= min_ms)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzerCounts {
    pub total_dependencies: usize,
    pub conflict_count: usize,
    pub list_count: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzerNodeDto {
    pub id: String,
    pub node_idx: usize,
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
    pub requested_version: Option<String>,
    pub kind: String,
    pub classifier: Option<String>,
    pub scope: String,
    pub optional: bool,
    pub status: String,
    pub is_conflict: bool,
    pub is_omitted: bool,
    pub winning_version: String,
    pub conflicting_versions: Vec<String>,
    pub direct_size: Option<u64>,
    pub deep_size: Option<u64>,
    pub direct_size_text: String,
    pub deep_size_text: String,
    pub matches_search: bool,
    pub direct_parent_count: usize,
    pub root_direct_group: Option<String>,
    pub root_direct_artifact: Option<String>,
    pub children: Vec<AnalyzerNodeDto>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageNodeDto {
    pub id: String,
    pub left_node_id: Option<String>,
    pub node_idx: usize,
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
    pub requested_version: Option<String>,
    pub scope: String,
    pub status: String,
    pub is_conflict: bool,
    pub is_direct_dependency: bool,
    pub root_direct_group: Option<String>,
    pub root_direct_artifact: Option<String>,
    pub children: Vec<UsageNodeDto>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzerSnapshot {
    pub tab_id: String,
    pub pom_path: String,
    pub project_name: String,
    pub synced: bool,
    pub unsynced_reason: Option<String>,
    pub stale: bool,
    pub state: AnalyzerUiState,
    pub conflict_color: String,
    pub search_background_color: String,
    pub counts: AnalyzerCounts,
    pub items: Vec<AnalyzerNodeDto>,
    pub selected_key: Option<String>,
    pub usage_tree: Vec<UsageNodeDto>,
    pub strings: UiStrings,
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        let tenths = (bytes * 10 + (1024 * 1024) / 2) / (1024 * 1024);
        format!("{}.{} MB", tenths / 10, tenths % 10)
    }
}

fn status_str(status: DependencyStatus) -> &'static str {
    match status {
        DependencyStatus::Resolved => "resolved",
        DependencyStatus::OmittedForConflict => "omittedForConflict",
        DependencyStatus::OmittedForDuplicate => "omittedForDuplicate",
        DependencyStatus::VersionManaged => "versionManaged",
    }
}

fn ga_key(group: &str, artifact: &str) -> String {
    format!("{group}:{artifact}")
}

fn matches_query(
    group: &str,
    artifact: &str,
    version: &str,
    req: Option<&str>,
    query: &str,
) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return false;
    }
    let ql = q.to_ascii_lowercase();
    group.to_ascii_lowercase().contains(&ql)
        || artifact.to_ascii_lowercase().contains(&ql)
        || version.to_ascii_lowercase().contains(&ql)
        || req.is_some_and(|r| r.to_ascii_lowercase().contains(&ql))
        || format!("{group}:{artifact}")
            .to_ascii_lowercase()
            .contains(&ql)
}

pub fn prepare_nodes(
    synced_nodes: &[MavenDependencyNode],
    pom_xml: Option<&str>,
    synced: bool,
) -> (Vec<MavenDependencyNode>, bool) {
    if !synced_nodes.is_empty() {
        (synced_nodes.to_vec(), synced)
    } else if let Some(xml) = pom_xml {
        (parse_static_dependencies(xml), false)
    } else {
        (Vec::new(), synced)
    }
}

pub fn build_snapshot(
    tab_id: &str,
    pom_path: &str,
    project_name: &str,
    raw_nodes: &[MavenDependencyNode],
    synced: bool,
    stale: bool,
    state: &AnalyzerUiState,
    settings: &Settings,
    selected_key: Option<&str>,
    strings: UiStrings,
) -> AnalyzerSnapshot {
    build_snapshot_with_budget(
        tab_id,
        pom_path,
        project_name,
        raw_nodes,
        synced,
        stale,
        state,
        settings,
        selected_key,
        strings,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_snapshot_with_budget(
    tab_id: &str,
    pom_path: &str,
    project_name: &str,
    raw_nodes: &[MavenDependencyNode],
    synced: bool,
    stale: bool,
    state: &AnalyzerUiState,
    settings: &Settings,
    selected_key: Option<&str>,
    strings: UiStrings,
    budget: Option<CallBudget>,
) -> AnalyzerSnapshot {
    // 1. Visibility filter (Hide Test Scope drops `test` nodes & their subtrees, keeping root parent == None)
    let mut visible = vec![false; raw_nodes.len()];
    let mut children_map: Vec<Vec<usize>> = vec![Vec::new(); raw_nodes.len()];
    for (idx, n) in raw_nodes.iter().enumerate() {
        let is_root = n.parent.is_none();
        let parent_ok = match n.parent {
            None => true,
            Some(p) => (p as usize) < raw_nodes.len() && visible[p as usize],
        };
        let scope_ok = is_root || !state.hide_tests || !n.scope.eq_ignore_ascii_case("test");
        if parent_ok && scope_ok {
            visible[idx] = true;
            if let Some(p) = n.parent {
                children_map[p as usize].push(idx);
            }
        }
    }

    // 2. Direct root ancestor for each visible node (the direct child under root module)
    let mut direct_root_idx: Vec<Option<usize>> = vec![None; raw_nodes.len()];
    for (idx, n) in raw_nodes.iter().enumerate() {
        if !visible[idx] {
            continue;
        }
        if let Some(p) = n.parent.map(|v| v as usize) {
            if raw_nodes[p].parent.is_none() {
                direct_root_idx[idx] = Some(idx);
            } else {
                direct_root_idx[idx] = direct_root_idx[p];
            }
        }
    }

    // 3. Per-artifact metadata (winning version + distinct conflicting requested versions)
    #[derive(Default)]
    struct ArtifactMeta {
        winning_version: String,
        versions: BTreeSet<String>,
        has_omitted_conflict: bool,
        first_node_idx: usize,
        direct_parents: BTreeSet<(String, String)>,
        max_direct_size: Option<u64>,
        max_deep_size: Option<u64>,
    }

    // Compute subtree unique deep sizes only when Show Size is checked or sorting by size,
    // and only when the remaining call budget allows the DFS.
    let budget_allows_deep_sizes =
        budget.is_none_or(|b| has_call_budget(b, MIN_DEEP_SIZE_BUDGET_MS));
    let need_deep_sizes = budget_allows_deep_sizes
        && (state.show_size || settings.list_sort_mode == ListSortMode::Size);
    let deep_sizes = if need_deep_sizes {
        compute_deep_sizes(raw_nodes, &children_map, &visible)
    } else {
        vec![None; raw_nodes.len()]
    };

    let mut meta_map: BTreeMap<String, ArtifactMeta> = BTreeMap::new();
    for (idx, n) in raw_nodes.iter().enumerate() {
        if !visible[idx] || n.parent.is_none() {
            continue;
        }
        let key = ga_key(&n.group, &n.artifact);
        let entry = meta_map.entry(key).or_insert_with(|| ArtifactMeta {
            first_node_idx: idx,
            ..Default::default()
        });
        if entry.winning_version.is_empty()
            || matches!(
                n.status,
                DependencyStatus::Resolved | DependencyStatus::VersionManaged
            )
        {
            if !n.version.is_empty() {
                entry.winning_version = n.version.clone();
            }
        }
        if !n.version.is_empty() {
            entry.versions.insert(n.version.clone());
        }
        if let Some(req) = &n.requested_version
            && !req.is_empty()
        {
            entry.versions.insert(req.clone());
        }
        if n.status == DependencyStatus::OmittedForConflict {
            entry.has_omitted_conflict = true;
        }
        if let Some(dr_idx) = direct_root_idx[idx] {
            let dr = &raw_nodes[dr_idx];
            if dr.group != n.group || dr.artifact != n.artifact {
                entry
                    .direct_parents
                    .insert((dr.group.clone(), dr.artifact.clone()));
            }
        }
        if let Some(sz) = n.size_bytes {
            entry.max_direct_size = Some(entry.max_direct_size.map_or(sz, |m| m.max(sz)));
        }
        if let Some(ds) = deep_sizes[idx] {
            entry.max_deep_size = Some(entry.max_deep_size.map_or(ds, |m| m.max(ds)));
        }
    }

    let conflict_keys: BTreeSet<String> = meta_map
        .iter()
        .filter(|(_, m)| m.has_omitted_conflict || m.versions.len() > 1)
        .map(|(k, _)| k.clone())
        .collect();

    let total_visible_deps = visible
        .iter()
        .enumerate()
        .filter(|(i, v)| **v && raw_nodes[*i].parent.is_some())
        .count();

    let make_dto =
        |idx: usize, key_id: String, children: Vec<AnalyzerNodeDto>| -> AnalyzerNodeDto {
            let n = &raw_nodes[idx];
            let ga = ga_key(&n.group, &n.artifact);
            let meta = meta_map.get(&ga);
            let is_conflict = conflict_keys.contains(&ga);
            let winning = meta
                .map(|m| m.winning_version.clone())
                .filter(|w| !w.is_empty())
                .unwrap_or_else(|| n.version.clone());
            let conflicting: Vec<String> = meta
                .map(|m| {
                    m.versions
                        .iter()
                        .filter(|v| *v != &winning)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let direct_size = n
                .size_bytes
                .or_else(|| meta.and_then(|m| m.max_direct_size));
            let deep_size = deep_sizes[idx].or_else(|| meta.and_then(|m| m.max_deep_size));
            let dr = direct_root_idx[idx].map(|ri| (&raw_nodes[ri].group, &raw_nodes[ri].artifact));
            AnalyzerNodeDto {
                id: key_id,
                node_idx: idx,
                group_id: n.group.clone(),
                artifact_id: n.artifact.clone(),
                version: n.version.clone(),
                requested_version: n.requested_version.clone(),
                kind: n.kind.clone(),
                classifier: n.classifier.clone(),
                scope: n.scope.clone(),
                optional: n.optional,
                status: status_str(n.status).to_owned(),
                is_conflict,
                is_omitted: matches!(
                    n.status,
                    DependencyStatus::OmittedForConflict | DependencyStatus::OmittedForDuplicate
                ),
                winning_version: winning,
                conflicting_versions: conflicting,
                direct_size,
                deep_size,
                direct_size_text: direct_size.map(format_bytes).unwrap_or_default(),
                deep_size_text: deep_size.map(format_bytes).unwrap_or_default(),
                matches_search: matches_query(
                    &n.group,
                    &n.artifact,
                    &n.version,
                    n.requested_version.as_deref(),
                    &state.search,
                ),
                direct_parent_count: meta.map(|m| m.direct_parents.len()).unwrap_or(0),
                root_direct_group: dr.map(|(g, _)| g.clone()),
                root_direct_artifact: dr.map(|(_, a)| a.clone()),
                children,
            }
        };

    // 4. Build left pane items according to view_mode
    let mut items: Vec<AnalyzerNodeDto> = match state.view_mode {
        AnalyzerViewMode::Conflicts => {
            let mut list: Vec<AnalyzerNodeDto> = conflict_keys
                .iter()
                .filter_map(|ga| {
                    let meta = meta_map.get(ga)?;
                    let dto = make_dto(meta.first_node_idx, ga.clone(), Vec::new());
                    if !state.search.trim().is_empty() && !dto.matches_search {
                        return None;
                    }
                    Some(dto)
                })
                .collect();
            sort_flat_nodes(&mut list, settings.list_sort_mode);
            list
        }
        AnalyzerViewMode::List => {
            let mut list: Vec<AnalyzerNodeDto> = meta_map
                .iter()
                .filter_map(|(ga, meta)| {
                    let dto = make_dto(meta.first_node_idx, ga.clone(), Vec::new());
                    if !state.search.trim().is_empty() && !dto.matches_search {
                        return None;
                    }
                    Some(dto)
                })
                .collect();
            sort_flat_nodes(&mut list, settings.list_sort_mode);
            list
        }
        AnalyzerViewMode::Tree => {
            let mut root_dtos = Vec::new();
            for (idx, n) in raw_nodes.iter().enumerate() {
                if visible[idx] && n.parent.is_none() {
                    if let Some(dto) =
                        build_tree_dto(idx, raw_nodes, &children_map, &make_dto, state)
                    {
                        root_dtos.push(dto);
                    }
                }
            }
            // If there is a single synthetic project root node, expose direct deps cleanly or keep project root
            root_dtos
        }
    };

    // Keep deterministic tree search highlights even if Filter is off
    if state.view_mode != AnalyzerViewMode::Tree && !state.search.trim().is_empty() {
        for item in &mut items {
            item.matches_search = true;
        }
    }

    // 5. Resolve effective selected artifact key (group:artifact) & build right-hand reverse usage paths
    let effective_selected = selected_key
        .map(str::to_owned)
        .or_else(|| first_selectable_ga(&items));

    let usage_tree = match effective_selected.as_deref() {
        Some(ga) => {
            build_reverse_usage_tree(ga, raw_nodes, &visible, &direct_root_idx, &conflict_keys)
        }
        None => Vec::new(),
    };

    AnalyzerSnapshot {
        tab_id: tab_id.to_owned(),
        pom_path: pom_path.to_owned(),
        project_name: project_name.to_owned(),
        synced,
        unsynced_reason: (!synced).then(|| "notSynced".to_owned()),
        stale,
        state: state.clone(),
        conflict_color: settings.conflict_color.clone(),
        search_background_color: settings.search_background_color.clone(),
        counts: AnalyzerCounts {
            total_dependencies: total_visible_deps,
            conflict_count: conflict_keys.len(),
            list_count: meta_map.len(),
        },
        items,
        selected_key: effective_selected,
        usage_tree,
        strings,
    }
}

fn first_selectable_ga(items: &[AnalyzerNodeDto]) -> Option<String> {
    for item in items {
        if !item.group_id.is_empty() || !item.artifact_id.is_empty() {
            if item.children.is_empty() {
                return Some(ga_key(&item.group_id, &item.artifact_id));
            }
            if let Some(child) = item.children.first() {
                return Some(ga_key(&child.group_id, &child.artifact_id));
            }
            return Some(ga_key(&item.group_id, &item.artifact_id));
        }
    }
    None
}

fn build_tree_dto<F>(
    idx: usize,
    raw_nodes: &[MavenDependencyNode],
    children_map: &[Vec<usize>],
    make_dto: &F,
    state: &AnalyzerUiState,
) -> Option<AnalyzerNodeDto>
where
    F: Fn(usize, String, Vec<AnalyzerNodeDto>) -> AnalyzerNodeDto,
{
    let mut children = Vec::new();
    for &cidx in &children_map[idx] {
        if let Some(cdto) = build_tree_dto(cidx, raw_nodes, children_map, make_dto, state) {
            children.push(cdto);
        }
    }
    let key_id = format!("node:{idx}");
    let dto = make_dto(idx, key_id, children);
    if state.filter_tree && !state.search.trim().is_empty() && raw_nodes[idx].parent.is_some() {
        if !dto.matches_search && dto.children.is_empty() {
            return None;
        }
    }
    Some(dto)
}

fn sort_flat_nodes(items: &mut [AnalyzerNodeDto], mode: ListSortMode) {
    items.sort_by(|a, b| match mode {
        ListSortMode::ArtifactId => a
            .artifact_id
            .to_ascii_lowercase()
            .cmp(&b.artifact_id.to_ascii_lowercase())
            .then_with(|| a.group_id.cmp(&b.group_id)),
        ListSortMode::GroupId => a
            .group_id
            .to_ascii_lowercase()
            .cmp(&b.group_id.to_ascii_lowercase())
            .then_with(|| a.artifact_id.cmp(&b.artifact_id)),
        ListSortMode::Size => b
            .deep_size
            .unwrap_or(0)
            .cmp(&a.deep_size.unwrap_or(0))
            .then_with(|| {
                a.artifact_id
                    .to_ascii_lowercase()
                    .cmp(&b.artifact_id.to_ascii_lowercase())
            }),
    });
}

fn compute_deep_sizes(
    raw_nodes: &[MavenDependencyNode],
    children_map: &[Vec<usize>],
    visible: &[bool],
) -> Vec<Option<u64>> {
    let mut ga_table: HashMap<(&str, &str), usize> = HashMap::new();
    let mut ga_ids = vec![0usize; raw_nodes.len()];
    for (idx, n) in raw_nodes.iter().enumerate() {
        if !visible[idx] {
            continue;
        }
        let next_id = ga_table.len();
        let id = *ga_table
            .entry((n.group.as_str(), n.artifact.as_str()))
            .or_insert(next_id);
        ga_ids[idx] = id;
    }

    fn dfs(
        idx: usize,
        raw_nodes: &[MavenDependencyNode],
        children_map: &[Vec<usize>],
        visible: &[bool],
        ga_ids: &[usize],
        visited: &mut [bool],
        out: &mut [Option<u64>],
    ) -> (HashMap<usize, u64>, u64) {
        if !visible[idx] || visited[idx] {
            return (HashMap::new(), 0);
        }
        visited[idx] = true;

        let mut map: HashMap<usize, u64> = HashMap::new();
        let mut sum: u64 = 0;

        for &cidx in &children_map[idx] {
            let (mut child_map, mut child_sum) =
                dfs(cidx, raw_nodes, children_map, visible, ga_ids, visited, out);
            if child_map.is_empty() {
                continue;
            }
            if child_map.len() > map.len() {
                std::mem::swap(&mut map, &mut child_map);
                std::mem::swap(&mut sum, &mut child_sum);
            }
            for (ga, sz) in child_map {
                match map.get_mut(&ga) {
                    Some(prev) => {
                        if sz > *prev {
                            sum = sum.saturating_add(sz - *prev);
                            *prev = sz;
                        }
                    }
                    None => {
                        sum = sum.saturating_add(sz);
                        map.insert(ga, sz);
                    }
                }
            }
        }

        let n = &raw_nodes[idx];
        if n.parent.is_some()
            && n.status != DependencyStatus::OmittedForConflict
            && let Some(sz) = n.size_bytes
        {
            let ga = ga_ids[idx];
            match map.get_mut(&ga) {
                Some(prev) => {
                    if sz > *prev {
                        sum = sum.saturating_add(sz - *prev);
                        *prev = sz;
                    }
                }
                None => {
                    sum = sum.saturating_add(sz);
                    map.insert(ga, sz);
                }
            }
        }

        out[idx] = (!map.is_empty()).then_some(sum);
        (map, sum)
    }

    let mut out = vec![None; raw_nodes.len()];
    let mut visited = vec![false; raw_nodes.len()];
    for idx in 0..raw_nodes.len() {
        if visible[idx] && !visited[idx] && raw_nodes[idx].parent.is_none() {
            dfs(
                idx,
                raw_nodes,
                children_map,
                visible,
                &ga_ids,
                &mut visited,
                &mut out,
            );
        }
    }
    for idx in 0..raw_nodes.len() {
        if visible[idx] && !visited[idx] {
            dfs(
                idx,
                raw_nodes,
                children_map,
                visible,
                &ga_ids,
                &mut visited,
                &mut out,
            );
        }
    }
    out
}

/// Build Maven Helper's signature right-hand reverse dependency path tree:
/// Root of right tree = occurrences of selected `(group, artifact)`,
/// Children = nodes that pulled it in, walking upward until the direct dependency of the POM.
fn build_reverse_usage_tree(
    target_ga: &str,
    raw_nodes: &[MavenDependencyNode],
    visible: &[bool],
    direct_root_idx: &[Option<usize>],
    conflict_keys: &BTreeSet<String>,
) -> Vec<UsageNodeDto> {
    let mut matching_indices = Vec::new();
    for (idx, n) in raw_nodes.iter().enumerate() {
        if visible[idx] && n.parent.is_some() && ga_key(&n.group, &n.artifact) == target_ga {
            matching_indices.push(idx);
        }
    }
    if matching_indices.is_empty() {
        return Vec::new();
    }

    // Group paths into a merged reverse tree (keyed by (group, artifact, version, status) per level)
    let mut root_map: Vec<UsageNodeDto> = Vec::new();
    for occ_idx in matching_indices {
        // Walk from occ_idx up to direct child of root module (stop before parent == None root module,
        // unless we include root module as well; including up to direct dep gives actionable Exclude/Remove).
        let mut chain = Vec::new();
        let mut cur = Some(occ_idx);
        let mut guard = 0;
        while let Some(ci) = cur {
            if guard > 64 {
                break;
            }
            guard += 1;
            let node = &raw_nodes[ci];
            if node.parent.is_none() {
                break;
            }
            chain.push(ci);
            cur = node.parent.map(|p| p as usize);
        }
        if chain.is_empty() {
            continue;
        }
        insert_usage_chain(
            &mut root_map,
            &chain,
            0,
            raw_nodes,
            direct_root_idx,
            conflict_keys,
            "u",
        );
    }

    root_map
}

fn insert_usage_chain(
    siblings: &mut Vec<UsageNodeDto>,
    chain: &[usize],
    depth: usize,
    raw_nodes: &[MavenDependencyNode],
    direct_root_idx: &[Option<usize>],
    conflict_keys: &BTreeSet<String>,
    prefix_id: &str,
) {
    if depth >= chain.len() {
        return;
    }
    let idx = chain[depth];
    let n = &raw_nodes[idx];
    let is_direct = depth + 1 == chain.len()
        && n.parent
            .is_some_and(|p| raw_nodes[p as usize].parent.is_none());
    let dr = direct_root_idx[idx]
        .map(|ri| (raw_nodes[ri].group.clone(), raw_nodes[ri].artifact.clone()));
    let ga = ga_key(&n.group, &n.artifact);
    let is_conflict =
        n.status == DependencyStatus::OmittedForConflict || conflict_keys.contains(&ga);

    if let Some(pos) = siblings.iter().position(|s| {
        s.group_id == n.group
            && s.artifact_id == n.artifact
            && s.version == n.version
            && s.requested_version == n.requested_version
            && s.status == status_str(n.status)
    }) {
        insert_usage_chain(
            &mut siblings[pos].children,
            chain,
            depth + 1,
            raw_nodes,
            direct_root_idx,
            conflict_keys,
            prefix_id,
        );
        return;
    }

    let id = format!("{prefix_id}:{idx}:{depth}");
    let mut dto = UsageNodeDto {
        id: id.clone(),
        left_node_id: Some(format!("node:{idx}")),
        node_idx: idx,
        group_id: n.group.clone(),
        artifact_id: n.artifact.clone(),
        version: n.version.clone(),
        requested_version: n.requested_version.clone(),
        scope: n.scope.clone(),
        status: status_str(n.status).to_owned(),
        is_conflict,
        is_direct_dependency: is_direct,
        root_direct_group: dr.as_ref().map(|(g, _)| g.clone()),
        root_direct_artifact: dr.as_ref().map(|(_, a)| a.clone()),
        children: Vec::new(),
    };
    insert_usage_chain(
        &mut dto.children,
        chain,
        depth + 1,
        raw_nodes,
        direct_root_idx,
        conflict_keys,
        &id,
    );
    siblings.push(dto);
}
