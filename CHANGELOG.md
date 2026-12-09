# Changelog

## 1.0.0
- Ported JetBrains Maven Helper (`krasa/MavenHelper`) UI and workflow to OpenIDEA Plugin API `^1.22`:
  - `pom.xml` **Dependency Analyzer** custom editor (`layout = "split"` alongside `pom.xml`) with Conflicts, List, Tree, reverse usage path tree, search history, Filter, Show GroupId, Show Size, Hide Test Scope, Jump to Source, Exclude, Remove Dependency, Copy Coordinates, and customizable conflict/search colors.
  - **Run Maven Goal** & **Run Maven Goal on Root Module** SpeedSearch popups with inline Goal Editor, macro/alias expansion, Plugin-Aware Goals, Surefire/Failsafe Test File Run/Debug, Create Run Configuration, and Open Terminal.
  - `mh` Run Anything integration, integrated terminal execution (`mvnd`), and English / Simplified Chinese localization.
