# Maven Helper for OpenIDEA

A faithful port of [JetBrains Maven Helper](https://plugins.jetbrains.com/plugin/7179-mavenhelper) (`krasa/MavenHelper`) for OpenIDEA:

- **Dependency Analyzer (`pom.xml` / `pom-*.xml` custom editor with bottom Text | Dependency Analyzer tabs)**:
  - **Conflicts** / **All Dependencies as List** / **All Dependencies as Tree** modes
  - Search with persistent history dropdown and **Filter** tree pruning
  - **Show GroupId**, **Show Size** (direct & deep transitive JAR sizes), **Hide Test Scope**
  - **Expand All** / **Collapse All**, **Refresh UI** (auto-highlights when `pom.xml` changes), **Reimport**, and **No Conflicts** status indicator
  - Split pane with **reverse dependency usage paths** showing why any artifact or conflict is pulled in
  - Right-click context menus: **Jump to Left Tree**, **Jump to Source** (`pom.xml` exact line/column), **Exclude** (`<exclusions>` insertion), **Remove Dependency**, **Copy Coordinates**
- **Quick Run Maven Goal (`Ctrl+Alt+R` / `Cmd+Alt+R`) & Root Module (`Ctrl+Shift+Alt+R` / `Cmd+Shift+Alt+R`)**:
  - Instant SpeedSearch popup with **Run Test File** / **Debug Test File** (inspects Surefire/Failsafe skip & excludes), Goal presets, **Plugin-Aware Goals**, module **Plugins & Mojos**, **Edit and Run**, **Create Run Configuration**, **New Goal**, and `Delete` shortcut
- **Built-in Macros & Custom Aliases**:
  - `$moduleName$`, `$class$`, `$classWithMethod$`, `$fullClass$`, `$fullClassWithMethod$`, `$modules$`, `$version$`, plus user-defined aliases
- **Terminal Integration & Run Anything**:
  - **Open Terminal at Current Maven Module Path** & optional integrated terminal execution (`mvn`, `mvnd`; use the built-in runner for `./mvnw`)
  - Run Anything `mh <goal>` support
