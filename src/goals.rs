use crate::pom_xml::{TestPluginConfig, inspect_surefire_failsafe};
use crate::settings::{AliasEntry, GoalEntry};
use openidea_plugin::{MavenPluginInfo, MavenProjectInfo};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestTarget {
    pub file_path: String,
    pub class_name: String,
    pub full_class_name: String,
    pub method_name: Option<String>,
    pub is_integration_test: bool,
}

impl TestTarget {
    pub fn class_with_method(&self) -> String {
        match &self.method_name {
            Some(m) => format!("{}#{m}", self.class_name),
            None => self.class_name.clone(),
        }
    }

    pub fn full_class_with_method(&self) -> String {
        match &self.method_name {
            Some(m) => format!("{}#{m}", self.full_class_name),
            None => self.full_class_name.clone(),
        }
    }
}

/// Inspect Java/Kotlin source + 0-based caret line to identify the test class and method.
pub fn extract_test_target(path: &str, text: &str, caret_line: u32) -> Option<TestTarget> {
    let norm = path.replace('\\', "/");
    let ext = norm.rsplit('.').next()?.to_ascii_lowercase();
    if ext != "java" && ext != "kt" {
        return None;
    }

    let file_stem = norm.rsplit('/').next()?.rsplit_once('.')?.0;
    let is_test_named = file_stem.ends_with("Test")
        || file_stem.ends_with("Tests")
        || file_stem.ends_with("TestCase")
        || file_stem.ends_with("IT")
        || file_stem.starts_with("Test");
    let has_test_ann = text.contains("@Test")
        || text.contains("@ParameterizedTest")
        || text.contains("@RepeatedTest")
        || text.contains("@TestFactory");
    if !is_test_named && !has_test_ann && !norm.contains("/src/test/") {
        return None;
    }

    let mut package_name: Option<String> = None;
    let mut class_name: Option<String> = None;
    let lines: Vec<&str> = text.lines().collect();
    for line in &lines {
        let trimmed = line.trim();
        if package_name.is_none()
            && let Some(rest) = trimmed.strip_prefix("package ")
        {
            let pkg = rest.trim_end_matches(';').trim();
            if !pkg.is_empty() {
                package_name = Some(pkg.to_owned());
            }
        }
        if class_name.is_none()
            && let Some(c) = parse_class_decl(trimmed)
        {
            class_name = Some(c);
        }
    }

    let simple_class = class_name.unwrap_or_else(|| file_stem.to_owned());
    let full_class_name = match package_name {
        Some(pkg) => format!("{pkg}.{simple_class}"),
        None => simple_class.clone(),
    };

    let method_name = detect_test_method(&lines, caret_line as usize, &ext);
    let is_integration_test = file_stem.ends_with("IT") || file_stem.ends_with("ITCase");

    Some(TestTarget {
        file_path: norm,
        class_name: simple_class,
        full_class_name,
        method_name,
        is_integration_test,
    })
}

fn parse_class_decl(trimmed: &str) -> Option<String> {
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for i in 0..tokens.len() {
        if tokens[i] == "class"
            && let Some(next) = tokens.get(i + 1)
        {
            let name: String = next
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn detect_test_method(lines: &[&str], caret_line: usize, ext: &str) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let idx = caret_line.min(lines.len().saturating_sub(1));
    // Walk backwards from caret_line looking for the enclosing/nearest test method signature
    for i in (0..=idx).rev() {
        let trimmed = lines[i].trim();
        if let Some(m) = parse_method_signature(trimmed, ext) {
            // Check previous 1..4 non-empty lines for @Test-style annotation OR method name starts with `test`
            let mut annotated = m.starts_with("test");
            for j in (i.saturating_sub(4)..i).rev() {
                let prev = lines[j].trim();
                if prev.contains("@Test")
                    || prev.contains("@ParameterizedTest")
                    || prev.contains("@RepeatedTest")
                    || prev.contains("@TestFactory")
                {
                    annotated = true;
                    break;
                }
                if prev.ends_with('}') || prev.ends_with(';') {
                    break;
                }
            }
            if annotated {
                return Some(m);
            }
        }
        // Stop if we hit class declaration
        if trimmed.contains("class ") && trimmed.contains('{') {
            break;
        }
    }
    None
}

fn parse_method_signature(trimmed: &str, ext: &str) -> Option<String> {
    if trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with('@')
    {
        return None;
    }
    if ext == "kt" {
        if let Some(pos) = trimmed.find("fun ") {
            let after = &trimmed[pos + 4..];
            let name = if let Some(inner) = after.strip_prefix('`') {
                inner.split('`').next().map(str::to_owned)
            } else {
                Some(
                    after
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect(),
                )
            }?;
            if !name.is_empty() && after.contains('(') {
                return Some(name);
            }
        }
        return None;
    }
    // Java: e.g. `@Test void myTest()` or `public void testFoo() throws Exception {`
    let paren = trimmed.find('(')?;
    let before = trimmed[..paren].trim();
    if before.contains('=')
        || before.starts_with("if")
        || before.starts_with("for")
        || before.starts_with("while")
    {
        return None;
    }
    let tokens: Vec<&str> = before.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    let last = *tokens.last()?;
    let ident: String = last
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if ident.is_empty()
        || matches!(
            ident.as_str(),
            "new" | "return" | "throw" | "class" | "if" | "for" | "switch"
        )
    {
        None
    } else {
        Some(ident)
    }
}

#[derive(Clone, Debug, Default)]
pub struct MacroContext<'a> {
    pub module_name: &'a str,
    pub modules_list: &'a str,
    pub version: &'a str,
    pub test: Option<&'a TestTarget>,
}

/// Apply configured custom aliases first (up to a few passes, guarded against self-cycles),
/// then substitute built-in IntelliJ Maven Helper macros.
pub fn expand_command_line(raw: &str, aliases: &[AliasEntry], ctx: &MacroContext<'_>) -> String {
    let mut out = raw.trim().to_owned();
    for _ in 0..4 {
        let prev = out.clone();
        for alias in aliases {
            if !alias.from.is_empty() && out.contains(&alias.from) {
                out = out.replace(&alias.from, &alias.to);
            }
        }
        if out == prev {
            break;
        }
    }

    let class_name = ctx.test.map(|t| t.class_name.as_str()).unwrap_or("");
    let full_class = ctx.test.map(|t| t.full_class_name.as_str()).unwrap_or("");
    let class_method = ctx
        .test
        .map(TestTarget::class_with_method)
        .unwrap_or_default();
    let full_class_method = ctx
        .test
        .map(TestTarget::full_class_with_method)
        .unwrap_or_default();

    out.replace("$moduleName$", ctx.module_name)
        .replace("$modules$", ctx.modules_list)
        .replace("$version$", ctx.version)
        .replace("$classWithMethod$", &class_method)
        .replace("$fullClassWithMethod$", &full_class_method)
        .replace("$fullClass$", full_class)
        .replace("$class$", class_name)
}

/// Tokenize a Maven goal string respecting single & double quotes.
pub fn tokenize_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    let mut has_token = false;

    for ch in input.chars() {
        if escape {
            current.push(ch);
            escape = false;
            has_token = true;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escape = true;
            has_token = true;
            continue;
        }
        match quote {
            Some(q) if ch == q => {
                quote = None;
            }
            Some(_) => {
                current.push(ch);
            }
            None if ch == '\'' || ch == '"' => {
                quote = Some(ch);
                has_token = true;
            }
            None if ch.is_whitespace() => {
                if has_token {
                    args.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            None => {
                current.push(ch);
                has_token = true;
            }
        }
    }
    if has_token {
        args.push(current);
    }
    args
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginGoalView {
    pub command_line: String,
    pub name: String,
    pub matched_plugin: String,
}

/// Match `pluginAwareGoals` against the module's plugins by prefix, artifactId, or explicit group:artifact.
pub fn matching_plugin_goals(
    plugins: &[MavenPluginInfo],
    plugin_aware_goals: &[GoalEntry],
) -> Vec<PluginGoalView> {
    let mut out = Vec::new();
    for entry in plugin_aware_goals {
        let cmd = entry.command_line.trim();
        if cmd.is_empty() {
            continue;
        }
        let goal_prefix = cmd.split_whitespace().next().unwrap_or("");
        let target_plugin = goal_prefix.split(':').next().unwrap_or("");
        if let Some(p) = plugins.iter().find(|p| {
            (!p.prefix.is_empty() && p.prefix.eq_ignore_ascii_case(target_plugin))
                || p.artifact_id.eq_ignore_ascii_case(target_plugin)
                || format!("{}:{}", p.group_id, p.artifact_id).eq_ignore_ascii_case(target_plugin)
                || (p.artifact_id.starts_with(target_plugin)
                    && p.artifact_id.ends_with("-maven-plugin"))
        }) {
            out.push(PluginGoalView {
                command_line: entry.command_line.clone(),
                name: entry.display_label().to_owned(),
                matched_plugin: if !p.prefix.is_empty() {
                    p.prefix.clone()
                } else {
                    p.artifact_id.clone()
                },
            });
        }
    }
    out
}

/// Build Maven CLI goals to run/debug a single test file (matching Maven Helper RunTestFileAction).
pub fn build_test_file_goals(
    pom_cfg: &TestPluginConfig,
    target: &TestTarget,
    include_method: bool,
) -> Vec<String> {
    let selector = if include_method {
        target.full_class_with_method()
    } else {
        target.full_class_name.clone()
    };
    let mut goals = vec!["test-compile".to_owned()];

    if target.is_integration_test || pom_cfg.has_failsafe && !pom_cfg.has_surefire {
        goals.push("failsafe:integration-test".into());
        goals.push(format!("-Dit.test={selector}"));
        if pom_cfg.skip_tests || pom_cfg.maven_test_skip {
            goals.push("-DskipITs=false".into());
            goals.push("-Dmaven.test.skip=false".into());
        }
    } else {
        goals.push("surefire:test".into());
        goals.push(format!("-Dtest={selector}"));
        if pom_cfg.skip_tests || pom_cfg.maven_test_skip {
            goals.push("-DskipTests=false".into());
            goals.push("-Dmaven.test.skip=false".into());
        }
        if !pom_cfg.surefire_excludes.is_empty() {
            goals.push("-Dsurefire.excludes=".into());
        }
        goals.push("-DfailIfNoTests=false".into());
    }
    goals
}

pub fn build_macro_context<'a>(
    module: &'a MavenProjectInfo,
    all_projects: &[MavenProjectInfo],
    _test: Option<&'a TestTarget>,
) -> (String, String, String) {
    let module_name = if !module.artifact_id.is_empty() {
        module.artifact_id.clone()
    } else {
        module.display_name.clone()
    };
    let mut mods = String::new();
    for (i, m) in all_projects.iter().enumerate() {
        if i > 0 {
            mods.push(',');
        }
        if !m.artifact_id.is_empty() {
            mods.push_str(&m.artifact_id);
        } else {
            mods.push_str(&m.display_name);
        }
    }
    (module_name, mods, module.version.clone())
}

pub fn inspect_test_config(pom_xml: Option<&str>) -> TestPluginConfig {
    pom_xml.map(inspect_surefire_failsafe).unwrap_or_default()
}
