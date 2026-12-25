# Changelog

## 1.2.1
- Fixed **Maven Helper: Open Dependency Analyzer** (and Run Anything `mh analyzer`) failing with `not found: the plugin declares no view "dependency-analyzer"` when the OpenIDEA host restricts `views.reveal` to `views`/`dialogs`: now falls back cleanly to opening the `dependency-analyzer-tab` WebTab beside the target `pom.xml` (#1).
- Tightened `call_budget` guards in Dependency Analyzer snapshot building, eager badge syncing, and multi-module POM resolution to avoid hitting the 5-second call timeout on large multi-module Maven projects (#1).

## 1.2.0
- Upgraded to OpenIDEA API `^1.26` (`openidea-plugin` SDK).
- Added theme-aware default conflict and search highlight colors using `appearance`.
- Switched Maven **Reimport** to a detached background task with `task-cancelled` and `call_budget` guards.
- Adopted `problems-changed-paths` for incremental POM refresh in Dependency Analyzer.
- Additional Dependency Analyzer and Maven goal improvements.

## 1.1.6
- Fixed the three `editor.title` quick actions (**Run Maven Goal**, **Reimport**, **Open Terminal**) disappearing from the `pom.xml` **Text** view after the plugin reloads (e.g. rebuilding a linked plugin): `plugin.ruyimg.maven-helper.isPom` is cleared by the host on reload and was only re-set on an `editor-focused` event, which never arrives while the pom editor is already focused. The last value is now restored on activation, and re-derived from the window's focused editor on every command, event and view call.

## 1.1.5
- Fixed **Ask Agent** always falling back to clipboard (*"Agent capability unavailable"*): OpenIDEA rejects `provider = ""` as `unknown agent`. Added an **Ask Agent provider** setting (`agentProvider`, defaulting to `claude` with fallback across `codex`, `gemini`, `opencode`).
- Improved permission handling when the optional `agents` capability has not been granted yet: copies the prompt to the clipboard, shows a localized instruction, and opens the plugin Permissions dialog via `host::open_permissions()`.
- Surfaced actual error details if starting an agent task fails for any other reason.

## 1.1.4
- Fixed Dependency Analyzer showing stale *"Maven model is not synced yet"* across multi-POM / multi-root workspaces by resolving `maven_dependencies` with full project-rooted POM paths (`pom_abs`) before falling back to relative paths and matching synced modules by coordinates when needed.
- Pushed refreshed snapshots to all open analyzer tabs immediately after **Reimport** completes, with `host::projects()` fallback when invoked from background events.
- Disambiguated open tabs (`pom-*.xml` vs `pom.xml`) via `doc.name` (`pomFileName`) during bootstrap so alternate POMs sharing coordinates don't resolve to the wrong module.
- Differentiated unlinked standard `pom.xml` vs unlinked `pom-*.xml` vs linked-but-unsynced modules in the info banner so users see exact next steps (e.g., `Add as Maven Project`).

## 1.1.3
- Moved the three quick-action buttons (`quick-run`, `reimport`, `open-terminal`) from `customEditor.toolbar` (which occupied a dedicated row above `pom.xml`) to the editor tab strip's top-right corner (`editor.title`), dynamically scoped to focused `pom.xml` / `pom-*.xml` editors via `plugin.ruyimg.maven-helper.isPom`.
- Aligned the Dependency Analyzer header and search box layout with JetBrains Maven Helper's original `GuiForm`: top action bar (`Refresh UI`, `Reimport`, conflict status pill, `Open in Tab`, `Ask Agent`, settings) above a clean 3-row mode/search/option grid placing the search input beside `Conflicts` and above `Show GroupId` / `Show Size` / `Hide Test Scope`, with `Expand All` / `Collapse All` aligned beside `All Dependencies as Tree`.
- Fixed **Reimport** crashing with `timed out after 5s` by wrapping `host::reload_maven()` in a cancellable background task (`host::begin_task`), raising the host call timeout to 60s.
- Optimized Dependency Analyzer performance: made subtree `deep_size` computation lazy (only when **Show Size** or size sort is active) and replaced the O(N²) algorithm with O(N log N) zero-String-clone bottom-up merging, skipped redundant `pom.xml` disk reads when Maven dependency models are already synced, and bounded/cleaned closed tab tracking entries.

## 1.1.2
- Assigned distinct OpenIDEA built-in icons (`run`, `refresh`, `terminal`) to the `quick-run`, `reimport`, and `open-terminal` commands so the three `pom.xml` / `pom-*.xml` custom editor toolbar buttons are visually distinct and adapt automatically to light/dark themes.

## 1.1.1
- Show live dependency conflict count pill badges (`TabBadge::Danger`, clamped cleanly to `99+`) on `dependency-analyzer-tab` WebTabs.
- Preserve transient Dependency Analyzer tree selection (`selectedLeftId`, `selectedRightId`, `selectedKey`) and expansion state across view moves (Detach / Re-dock), pre-populating `selectedKey` before initial snapshot push and cleaning up on `ProjectClosed`.
- Automatically register and sync restored `dependency-analyzer-tab` WebTabs on `ready` and `tab_visibility`.

## 1.1.0
- Switched `pom.xml` and `pom-*.xml` **Dependency Analyzer** custom editor from side-by-side split (`layout = "split"`) to IntelliJ IDEA-style bottom tabs (`layout = "tabs"`), opening on the default **Text** editor tab with a bottom **Text** | **Dependency Analyzer** tab strip.
- Updated `openidea-plugin` SDK dependency and `engines.openidea` minimum requirement to `^1.24` (OpenIDEA `v0.1.61`).

## 1.0.1
- Added `pom-*.xml` custom POM file support:
  - **Dependency Analyzer** opens on both `pom.xml` and `pom-*.xml`, displays dynamic direct-dependency file badges, tracks `file-saved` stale status for `pom-*.xml`, and resolves relative parent POM `<relativePath>` entries ending in `.xml`.
  - **Quick Run**, **Test File**, and **Run Anything** (`mh`) automatically pass `-f <pom-file>` for `pom-*.xml` targets (avoiding duplicates when `-f`, `-f=`, `--file`, or `--file=` is already specified).
  - Strictly gated OpenIDEA's built-in Maven runner (including Debug and Create Run Configuration) on linked Maven models, with in-popup and notification guidance to use **Run goals in integrated terminal** for unlinked standalone `pom-*.xml` files on OpenIDEA `v0.1.60`.
- Added **Open in Tab** (`[[contributes.webTabs]]`) and `customEditor.toolbar` quick actions (`quick-run`, `reimport`, `open-terminal`) on `pom.xml` / `pom-*.xml` custom editors.
- Added optional **Ask Agent** conflict resolution helper (uses optional `agents` capability with clipboard fallback).

## 1.0.0
- Ported JetBrains Maven Helper (`krasa/MavenHelper`) UI and workflow to OpenIDEA Plugin API `^1.23`:
  - `pom.xml` **Dependency Analyzer** custom editor (`layout = "split"` alongside `pom.xml`) with Conflicts, List, Tree, reverse usage path tree, search history, Filter, Show GroupId, Show Size, Hide Test Scope, Jump to Source, Exclude, Remove Dependency, Copy Coordinates, and customizable conflict/search colors.
  - **Run Maven Goal** & **Run Maven Goal on Root Module** SpeedSearch popups with inline Goal Editor, macro/alias expansion, Plugin-Aware Goals, Surefire/Failsafe Test File Run/Debug, Create Run Configuration, and Open Terminal.
  - `mh` Run Anything integration, integrated terminal execution (`mvnd`), and English / Simplified Chinese localization.
