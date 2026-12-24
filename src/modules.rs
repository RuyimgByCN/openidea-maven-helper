use openidea_plugin::MavenProjectInfo;

pub fn norm_path(p: &str) -> String {
    let mut s = p.replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_owned();
    }
    let trimmed = s.trim_end_matches('/');
    if trimmed.is_empty() && s.starts_with('/') {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Convert an absolute or project-relative path into a clean project-relative path
/// (`""` for project root, `"pom.xml"`, `"core/pom.xml"`, `"core/src/Main.java"`).
pub fn to_project_rel(path: &str, project_root: Option<&str>) -> String {
    let p = norm_path(path);
    if p.is_empty() {
        return String::new();
    }
    if let Some(root) = project_root {
        let r = norm_path(root);
        if !r.is_empty() && r != "/" {
            if p == r {
                return String::new();
            }
            if let Some(rest) = p.strip_prefix(&r).and_then(|s| s.strip_prefix('/')) {
                return rest.to_owned();
            }
        }
    }
    p
}

fn dir_matches_or_parent(dir_rel: &str, file_rel: &str) -> Option<usize> {
    if dir_rel.is_empty() {
        // Root project directory matches any relative path (rank 1 so it loses to deeper subdirectories
        // while staying distinguishable from non-matches).
        return Some(1);
    }
    if file_rel == dir_rel
        || file_rel
            .strip_prefix(dir_rel)
            .is_some_and(|rest| rest.starts_with('/'))
    {
        Some(dir_rel.len() + 2)
    } else {
        None
    }
}

fn pick_best_for_path<'a>(
    projects: &'a [MavenProjectInfo],
    path: &str,
    project_root: Option<&str>,
) -> Option<&'a MavenProjectInfo> {
    let p_rel = to_project_rel(path, project_root);
    if let Some(exact) = projects
        .iter()
        .find(|m| to_project_rel(&m.pom, project_root) == p_rel)
    {
        return Some(exact);
    }
    projects
        .iter()
        .filter_map(|m| {
            let d_rel = to_project_rel(&m.dir, project_root);
            dir_matches_or_parent(&d_rel, &p_rel).map(|score| (score, m))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, m)| m)
}

/// Resolve the active Maven module given selected paths (context menu / Project View)
/// and the active editor file path.
pub fn resolve_current_module<'a>(
    projects: &'a [MavenProjectInfo],
    selected_paths: &[String],
    editor_path: Option<&str>,
    project_root: Option<&str>,
) -> Option<&'a MavenProjectInfo> {
    if projects.is_empty() {
        return None;
    }
    for sp in selected_paths {
        if let Some(found) = pick_best_for_path(projects, sp, project_root) {
            return Some(found);
        }
    }
    if let Some(ep) = editor_path
        && let Some(found) = pick_best_for_path(projects, ep, project_root)
    {
        return Some(found);
    }
    projects.first()
}

/// Resolve the reactor root module: prefers the root-most ancestor of `current`.
pub fn resolve_root_module<'a>(
    projects: &'a [MavenProjectInfo],
    current: Option<&'a MavenProjectInfo>,
    project_root: Option<&str>,
) -> Option<&'a MavenProjectInfo> {
    if projects.is_empty() {
        return None;
    }
    if let Some(cur) = current {
        let cur_dir = to_project_rel(&cur.dir, project_root);
        let mut candidates: Vec<(usize, &MavenProjectInfo)> = projects
            .iter()
            .filter_map(|m| {
                let m_dir = to_project_rel(&m.dir, project_root);
                dir_matches_or_parent(&m_dir, &cur_dir).map(|_| (m_dir.len(), m))
            })
            .collect();
        candidates.sort_by_key(|(len, m)| (*len, !m.aggregated));
        if let Some((_, root)) = candidates.first() {
            return Some(*root);
        }
    }
    projects
        .iter()
        .min_by_key(|m| (to_project_rel(&m.dir, project_root).len(), !m.aggregated))
}

pub fn format_module_title(m: &MavenProjectInfo) -> String {
    if !m.artifact_id.is_empty() {
        m.artifact_id.clone()
    } else if !m.display_name.is_empty() {
        m.display_name.clone()
    } else {
        m.pom.clone()
    }
}
