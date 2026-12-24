use openidea_plugin::{DependencyStatus, MavenDependencyNode, Position, Range};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct XmlNode {
    pub name: String,
    pub open_start: usize,
    pub inner_start: usize,
    pub inner_end: usize,
    pub close_end: usize,
    pub children: Vec<XmlNode>,
}

impl XmlNode {
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        if self.children.is_empty()
            && self.inner_start <= self.inner_end
            && self.inner_end <= src.len()
        {
            src[self.inner_start..self.inner_end].trim()
        } else {
            ""
        }
    }

    pub fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| local_name(&c.name) == name)
    }

    pub fn child_text<'a>(&self, name: &str, src: &'a str) -> Option<&'a str> {
        let c = self.child(name)?;
        let t = c.text(src);
        (!t.is_empty()).then_some(t)
    }
}

fn local_name(raw: &str) -> &str {
    raw.rsplit(':').next().unwrap_or(raw)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestPluginConfig {
    pub skip_tests: bool,
    pub maven_test_skip: bool,
    pub has_surefire: bool,
    pub has_failsafe: bool,
    pub surefire_excludes: Vec<String>,
}

/// Parse an XML document into a span-preserving element tree.
pub fn parse_xml(src: &str) -> Vec<XmlNode> {
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut roots: Vec<XmlNode> = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if src[i..].starts_with("<!--") {
            if let Some(end) = src[i + 4..].find("-->") {
                i += 4 + end + 3;
            } else {
                break;
            }
            continue;
        }
        if src[i..].starts_with("<![CDATA[") {
            if let Some(end) = src[i + 9..].find("]]>") {
                i += 9 + end + 3;
            } else {
                break;
            }
            continue;
        }
        if src[i..].starts_with("<?") {
            if let Some(end) = src[i + 2..].find("?>") {
                i += 2 + end + 2;
            } else {
                break;
            }
            continue;
        }
        if src[i..].starts_with("<!") {
            if let Some(end) = src[i + 2..].find('>') {
                i += 2 + end + 1;
            } else {
                break;
            }
            continue;
        }

        let Some(tag_close_rel) = find_tag_close(src, i + 1) else {
            break;
        };
        let tag_close = i + 1 + tag_close_rel;
        let inside = src[i + 1..tag_close].trim();

        if let Some(close_name_raw) = inside.strip_prefix('/') {
            let close_name = close_name_raw.trim();
            if let Some(pos) = stack.iter().rposition(|n| n.name == close_name) {
                while stack.len() > pos {
                    let mut finished = stack.pop().expect("non-empty stack");
                    if stack.len() == pos {
                        finished.inner_end = i;
                        finished.close_end = tag_close + 1;
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(finished);
                        } else {
                            roots.push(finished);
                        }
                        break;
                    } else {
                        finished.inner_end = i;
                        finished.close_end = i;
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(finished);
                        }
                    }
                }
            }
        } else if !inside.is_empty() {
            let self_closing = inside.ends_with('/');
            let name_part = inside.trim_end_matches('/').trim();
            let name = name_part
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            if !name.is_empty() {
                let node = XmlNode {
                    name: name.to_owned(),
                    open_start: i,
                    inner_start: tag_close + 1,
                    inner_end: tag_close + 1,
                    close_end: tag_close + 1,
                    children: Vec::new(),
                };
                if self_closing {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(node);
                    } else {
                        roots.push(node);
                    }
                } else {
                    stack.push(node);
                }
            }
        }

        i = tag_close + 1;
    }

    while let Some(mut unclosed) = stack.pop() {
        unclosed.inner_end = src.len();
        unclosed.close_end = src.len();
        if let Some(parent) = stack.last_mut() {
            parent.children.push(unclosed);
        } else {
            roots.push(unclosed);
        }
    }

    roots
}

fn find_tag_close(src: &str, from: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut quote: Option<u8> = None;
    let mut idx = from;
    while idx < bytes.len() {
        let b = bytes[idx];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx - from),
            None => {}
        }
        idx += 1;
    }
    None
}

pub fn collect_properties(project: &XmlNode, src: &str) -> HashMap<String, String> {
    let mut props = HashMap::new();
    let parent_group = project
        .child("parent")
        .and_then(|p| p.child_text("groupId", src))
        .unwrap_or("");
    let parent_version = project
        .child("parent")
        .and_then(|p| p.child_text("version", src))
        .unwrap_or("");
    if !parent_group.is_empty() {
        props.insert("parent.groupId".into(), parent_group.into());
        props.insert("project.parent.groupId".into(), parent_group.into());
    }
    if !parent_version.is_empty() {
        props.insert("parent.version".into(), parent_version.into());
        props.insert("project.parent.version".into(), parent_version.into());
    }
    let group_id = project.child_text("groupId", src).unwrap_or(parent_group);
    let artifact_id = project.child_text("artifactId", src).unwrap_or("");
    let version = project.child_text("version", src).unwrap_or(parent_version);
    if !group_id.is_empty() {
        props.insert("project.groupId".into(), group_id.into());
    }
    if !artifact_id.is_empty() {
        props.insert("project.artifactId".into(), artifact_id.into());
    }
    if !version.is_empty() {
        props.insert("project.version".into(), version.into());
    }
    if let Some(p) = project.child("properties") {
        for c in &p.children {
            let val = c.text(src);
            if !val.is_empty() {
                props.insert(local_name(&c.name).to_owned(), val.to_owned());
            }
        }
    }
    props
}

pub fn resolve_props(raw: &str, props: &HashMap<String, String>) -> String {
    let mut current = raw.trim().to_owned();
    for _ in 0..4 {
        let mut out = String::with_capacity(current.len());
        let mut cursor = 0;
        let mut changed = false;
        while let Some(rel) = current[cursor..].find("${") {
            let start = cursor + rel;
            out.push_str(&current[cursor..start]);
            if let Some(end_rel) = current[start + 2..].find('}') {
                let key = &current[start + 2..start + 2 + end_rel];
                if let Some(val) = props.get(key) {
                    out.push_str(val);
                    changed = true;
                } else {
                    out.push_str(&current[start..start + 2 + end_rel + 1]);
                }
                cursor = start + 2 + end_rel + 1;
            } else {
                out.push_str(&current[start..]);
                cursor = current.len();
                break;
            }
        }
        out.push_str(&current[cursor..]);
        current = out;
        if !changed {
            break;
        }
    }
    current
}

pub fn byte_offset_to_position(src: &str, byte_offset: usize) -> Position {
    let clamped = byte_offset.min(src.len());
    let slice = &src[..clamped];
    let mut line = 0u32;
    let mut last_line_start = 0usize;
    for (idx, b) in slice.bytes().enumerate() {
        if b == b'\n' {
            line += 1;
            last_line_start = idx + 1;
        }
    }
    let col: u32 = slice[last_line_start..].encode_utf16().count() as u32;
    Position::new(line, col)
}

pub fn position_to_utf16_offset(src: &str, pos: Position) -> usize {
    let mut line = 0u32;
    let mut utf16 = 0usize;
    let mut chars = src.chars().peekable();
    while line < pos.line {
        match chars.next() {
            Some('\n') => {
                line += 1;
                utf16 += 1;
            }
            Some(c) => utf16 += c.len_utf16(),
            None => return utf16,
        }
    }
    let mut col = 0u32;
    for ch in chars {
        if ch == '\n' || col >= pos.character {
            break;
        }
        col += ch.len_utf16() as u32;
        utf16 += ch.len_utf16();
    }
    utf16
}

pub fn range_to_utf16_offsets(src: &str, range: Range) -> (usize, usize) {
    let from = position_to_utf16_offset(src, range.start);
    let to = position_to_utf16_offset(src, range.end).max(from);
    (from, to)
}

/// Resolve `<parent><relativePath>` relative to the child POM directory (defaults to `"../pom.xml"`
/// when `<parent>` exists without an explicit `<relativePath>`; returns `None` when `<relativePath/>` is empty).
pub fn find_parent_relative_path(src: &str) -> Option<String> {
    let roots = parse_xml(src);
    let project = find_project_node(&roots)?;
    let parent = project.child("parent")?;
    match parent.child("relativePath") {
        Some(rel_node) => {
            let txt = rel_node.text(src);
            if txt.is_empty() {
                None
            } else {
                Some(txt.to_owned())
            }
        }
        None => Some("../pom.xml".to_owned()),
    }
}

pub fn merge_test_plugin_configs(configs: &[TestPluginConfig]) -> TestPluginConfig {
    let mut out = TestPluginConfig::default();
    for c in configs {
        out.skip_tests |= c.skip_tests;
        out.maven_test_skip |= c.maven_test_skip;
        out.has_surefire |= c.has_surefire;
        out.has_failsafe |= c.has_failsafe;
        for ex in &c.surefire_excludes {
            if !out.surefire_excludes.contains(ex) {
                out.surefire_excludes.push(ex.clone());
            }
        }
    }
    out
}

fn find_project_node<'a>(roots: &'a [XmlNode]) -> Option<&'a XmlNode> {
    roots
        .iter()
        .find(|n| local_name(&n.name) == "project")
        .or_else(|| roots.first())
}

fn resolve_dep_coords(
    dep: &XmlNode,
    src: &str,
    props: &HashMap<String, String>,
) -> (String, String, String, String, bool) {
    let g = dep
        .child_text("groupId", src)
        .map(|s| resolve_props(s, props))
        .unwrap_or_default();
    let a = dep
        .child_text("artifactId", src)
        .map(|s| resolve_props(s, props))
        .unwrap_or_default();
    let v = dep
        .child_text("version", src)
        .map(|s| resolve_props(s, props))
        .unwrap_or_default();
    let s = dep
        .child_text("scope", src)
        .map(|s| resolve_props(s, props))
        .unwrap_or_else(|| "compile".into());
    let opt = dep
        .child_text("optional", src)
        .is_some_and(|x| x.eq_ignore_ascii_case("true"));
    (g, a, v, s, opt)
}

fn collect_dep_lists<'a>(project: &'a XmlNode, include_dep_mgmt: bool) -> Vec<&'a XmlNode> {
    let mut lists = Vec::new();
    if let Some(deps) = project.child("dependencies") {
        lists.push(deps);
    }
    if let Some(profiles) = project.child("profiles") {
        for prof in &profiles.children {
            if local_name(&prof.name) == "profile"
                && let Some(deps) = prof.child("dependencies")
            {
                lists.push(deps);
            }
        }
    }
    if include_dep_mgmt {
        if let Some(dm) = project.child("dependencyManagement")
            && let Some(deps) = dm.child("dependencies")
        {
            lists.push(deps);
        }
        if let Some(profiles) = project.child("profiles") {
            for prof in &profiles.children {
                if local_name(&prof.name) == "profile"
                    && let Some(dm) = prof.child("dependencyManagement")
                    && let Some(deps) = dm.child("dependencies")
                {
                    lists.push(deps);
                }
            }
        }
    }
    lists
}

fn find_dep_node<'a>(
    project: &'a XmlNode,
    src: &str,
    props: &HashMap<String, String>,
    group_id: &str,
    artifact_id: &str,
    include_dep_mgmt: bool,
) -> Option<&'a XmlNode> {
    for deps in collect_dep_lists(project, include_dep_mgmt) {
        for d in &deps.children {
            if local_name(&d.name) == "dependency" {
                let (g, a, ..) = resolve_dep_coords(d, src, props);
                if g == group_id && a == artifact_id {
                    return Some(d);
                }
            }
        }
    }
    None
}

/// Locate the 0-based UTF-16 position of a dependency inside `pom.xml`.
pub fn find_dependency_location(src: &str, group_id: &str, artifact_id: &str) -> Option<Position> {
    let roots = parse_xml(src);
    let project = find_project_node(&roots)?;
    let props = collect_properties(project, src);
    let dep = find_dep_node(project, src, &props, group_id, artifact_id, true)?;
    let anchor = dep
        .child("artifactId")
        .map(|n| n.open_start)
        .unwrap_or(dep.open_start);
    Some(byte_offset_to_position(src, anchor))
}

/// Detect line indentation around a byte offset.
fn line_indent_at(src: &str, offset: usize) -> String {
    let before = &src[..offset.min(src.len())];
    let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    src[line_start..offset.min(src.len())]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

fn detect_child_indent(dep: &XmlNode, src: &str) -> String {
    if let Some(first) = dep.children.first() {
        let ind = line_indent_at(src, first.open_start);
        if !ind.is_empty() {
            return ind;
        }
    }
    let parent_ind = line_indent_at(src, dep.open_start);
    format!("{parent_ind}    ")
}

fn detect_indent_unit(parent_ind: &str, child_ind: &str) -> String {
    if let Some(rest) = child_ind.strip_prefix(parent_ind)
        && !rest.is_empty()
    {
        return rest.to_owned();
    }
    "    ".into()
}

/// Build an edit inserting an `<exclusion>` block for `exclude_group:exclude_artifact`
/// inside the direct dependency `root_group:root_artifact`. Returns `Ok(None)` if already excluded.
pub fn build_exclude_edit(
    src: &str,
    root_group: &str,
    root_artifact: &str,
    exclude_group: &str,
    exclude_artifact: &str,
) -> Result<Option<(Range, String)>, String> {
    let roots = parse_xml(src);
    let project = find_project_node(&roots)
        .ok_or_else(|| "Could not find <project> element in pom.xml".to_owned())?;
    let props = collect_properties(project, src);
    let dep =
        find_dep_node(project, src, &props, root_group, root_artifact, true).ok_or_else(|| {
            format!("Dependency {root_group}:{root_artifact} was not found in pom.xml")
        })?;

    let dep_ind = line_indent_at(src, dep.open_start);
    let child_ind = detect_child_indent(dep, src);
    let unit = detect_indent_unit(&dep_ind, &child_ind);

    if let Some(exclusions) = dep.child("exclusions") {
        for ex in &exclusions.children {
            if local_name(&ex.name) == "exclusion" {
                let g = ex
                    .child_text("groupId", src)
                    .map(|s| resolve_props(s, &props))
                    .unwrap_or_default();
                let a = ex
                    .child_text("artifactId", src)
                    .map(|s| resolve_props(s, &props))
                    .unwrap_or_default();
                if (g == exclude_group || g == "*") && (a == exclude_artifact || a == "*") {
                    return Ok(None);
                }
            }
        }
        let ex_ind = line_indent_at(src, exclusions.open_start);
        let entry_ind = format!("{ex_ind}{unit}");
        let leaf_ind = format!("{entry_ind}{unit}");
        let insert_at = exclusions.inner_end;
        let line_start = src[..insert_at].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let at_line_start = src[line_start..insert_at]
            .chars()
            .all(|c| c == ' ' || c == '\t');
        let snippet = format!(
            "<exclusion>\n{leaf_ind}<groupId>{exclude_group}</groupId>\n{leaf_ind}<artifactId>{exclude_artifact}</artifactId>\n{entry_ind}</exclusion>"
        );
        let (replace_at, replacement) = if at_line_start {
            (line_start, format!("{entry_ind}{snippet}\n"))
        } else {
            (insert_at, format!("\n{entry_ind}{snippet}\n{ex_ind}"))
        };
        let pos = byte_offset_to_position(src, replace_at);
        return Ok(Some((Range::new(pos, pos), replacement)));
    }

    let insert_at = dep.inner_end;
    let line_start = src[..insert_at].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let at_line_start = src[line_start..insert_at]
        .chars()
        .all(|c| c == ' ' || c == '\t');
    let entry_ind = format!("{child_ind}{unit}");
    let leaf_ind = format!("{entry_ind}{unit}");
    let block = format!(
        "<exclusions>\n{entry_ind}<exclusion>\n{leaf_ind}<groupId>{exclude_group}</groupId>\n{leaf_ind}<artifactId>{exclude_artifact}</artifactId>\n{entry_ind}</exclusion>\n{child_ind}</exclusions>"
    );
    let (replace_at, replacement) = if at_line_start {
        (line_start, format!("{child_ind}{block}\n"))
    } else {
        (insert_at, format!("\n{child_ind}{block}\n{dep_ind}"))
    };
    let pos = byte_offset_to_position(src, replace_at);
    Ok(Some((Range::new(pos, pos), replacement)))
}

/// Build an edit removing the `<dependency>` matching `group_id:artifact_id`.
pub fn build_remove_dependency_edit(
    src: &str,
    group_id: &str,
    artifact_id: &str,
) -> Result<Option<(Range, String)>, String> {
    let roots = parse_xml(src);
    let project = find_project_node(&roots)
        .ok_or_else(|| "Could not find <project> element in pom.xml".to_owned())?;
    let props = collect_properties(project, src);
    let Some(dep) = find_dep_node(project, src, &props, group_id, artifact_id, false) else {
        return Ok(None);
    };

    let mut start = dep.open_start;
    let line_start = src[..start].rfind('\n').map(|i| i + 1).unwrap_or(0);
    if src[line_start..start]
        .chars()
        .all(|c| c == ' ' || c == '\t')
    {
        start = line_start;
    }

    let mut end = dep.close_end;
    let after = &src[end..];
    if let Some(nl) = after.find('\n') {
        if after[..nl]
            .chars()
            .all(|c| c == ' ' || c == '\t' || c == '\r')
        {
            end += nl + 1;
        }
    } else if after.chars().all(|c| c.is_whitespace()) {
        end = src.len();
    }

    let start_pos = byte_offset_to_position(src, start);
    let end_pos = byte_offset_to_position(src, end);
    Ok(Some((Range::new(start_pos, end_pos), String::new())))
}

pub fn inspect_surefire_failsafe(src: &str) -> TestPluginConfig {
    let mut cfg = TestPluginConfig::default();
    let roots = parse_xml(src);
    let Some(project) = find_project_node(&roots) else {
        return cfg;
    };
    let props = collect_properties(project, src);
    if props
        .get("skipTests")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    {
        cfg.skip_tests = true;
    }
    if props
        .get("maven.test.skip")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    {
        cfg.maven_test_skip = true;
    }

    let mut plugin_lists = Vec::new();
    if let Some(build) = project.child("build") {
        if let Some(plugins) = build.child("plugins") {
            plugin_lists.push(plugins);
        }
        if let Some(pm) = build.child("pluginManagement")
            && let Some(plugins) = pm.child("plugins")
        {
            plugin_lists.push(plugins);
        }
    }

    for plugins in plugin_lists {
        for p in &plugins.children {
            if local_name(&p.name) != "plugin" {
                continue;
            }
            let aid = p.child_text("artifactId", src).unwrap_or("");
            if aid == "maven-surefire-plugin" {
                cfg.has_surefire = true;
                if let Some(conf) = p.child("configuration") {
                    if conf
                        .child_text("skipTests", src)
                        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
                    {
                        cfg.skip_tests = true;
                    }
                    if conf
                        .child_text("skip", src)
                        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
                    {
                        cfg.skip_tests = true;
                    }
                    if let Some(excludes) = conf.child("excludes") {
                        for ex in &excludes.children {
                            let pat = ex.text(src);
                            if !pat.is_empty() {
                                cfg.surefire_excludes.push(pat.to_owned());
                            }
                        }
                    }
                }
            } else if aid == "maven-failsafe-plugin" {
                cfg.has_failsafe = true;
            }
        }
    }
    cfg
}

/// Static fallback dependency list parsed directly from `pom.xml` when synced model is unavailable.
pub fn parse_static_dependencies(src: &str) -> Vec<MavenDependencyNode> {
    let roots = parse_xml(src);
    let Some(project) = find_project_node(&roots) else {
        return Vec::new();
    };
    let props = collect_properties(project, src);
    let root_group = props.get("project.groupId").cloned().unwrap_or_default();
    let root_artifact = props
        .get("project.artifactId")
        .cloned()
        .unwrap_or_else(|| "pom.xml".into());
    let root_version = props.get("project.version").cloned().unwrap_or_default();

    let mut out = vec![MavenDependencyNode {
        group: root_group,
        artifact: root_artifact,
        version: root_version,
        kind: project
            .child_text("packaging", src)
            .unwrap_or("jar")
            .to_owned(),
        classifier: None,
        scope: String::new(),
        optional: false,
        status: DependencyStatus::Resolved,
        requested_version: None,
        size_bytes: None,
        parent: None,
    }];

    for deps in collect_dep_lists(project, false) {
        for d in &deps.children {
            if local_name(&d.name) != "dependency" {
                continue;
            }
            let (group, artifact, version, scope, optional) = resolve_dep_coords(d, src, &props);
            if group.is_empty() && artifact.is_empty() {
                continue;
            }
            out.push(MavenDependencyNode {
                group,
                artifact,
                version,
                kind: d.child_text("type", src).unwrap_or("jar").to_owned(),
                classifier: d.child_text("classifier", src).map(str::to_owned),
                scope,
                optional,
                status: DependencyStatus::Resolved,
                requested_version: None,
                size_bytes: None,
                parent: Some(0),
            });
        }
    }

    out
}
