# Changelog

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
