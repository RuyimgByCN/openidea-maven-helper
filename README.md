# Maven Helper for OpenIDEA

An independent Rust/WebAssembly port of [JetBrains Maven Helper](https://plugins.jetbrains.com/plugin/7179-mavenhelper) (`krasa/MavenHelper`) for OpenIDEA.

- **Minimum OpenIDEA version**: `v0.1.61` (Plugin API `^1.24`)
- **Publisher ID**: `ruyimg.maven-helper`
- **License**: Apache License 2.0 (see [LICENSE](LICENSE) and [NOTICE](NOTICE))

## Features

- **Dependency Analyzer (`pom.xml` / `pom-*.xml` Bottom Custom Editor Tabs & WebTab)**:
  - Opens `pom.xml` / `pom-*.xml` on the default **Text** editor tab with an IntelliJ IDEA-style bottom **Text** | **Dependency Analyzer** tab strip (`layout = "tabs"`)
  - **Conflicts** / **All Dependencies as List** / **All Dependencies as Tree** views, plus **Open in Tab** (`webTabs`), **Ask Agent** (optional conflict resolution helper), and top-right `pom.xml` editor tab bar quick actions (`editor.title`)
  - Search with persistent history dropdown, **Filter** tree pruning, **Hide Test Scope**, **Show GroupId**, **Show Size**, **Expand All**, **Collapse All**, **Refresh UI**, and **Reimport**
  - Reverse dependency usage tree showing every parent chain that pulls in an artifact or causes a version conflict
  - Context actions: **Jump to Left Tree**, **Jump to Source** (`pom.xml` line/column), **Exclude** (adds `<exclusions>` directly in `pom.xml`), **Remove Dependency** (removes `<dependency>` from `pom.xml`), and **Copy Coordinates**
- **Quick Run Maven Goal (`Ctrl+Alt+R` / `Cmd+Alt+R`) & Root Module (`Ctrl+Shift+Alt+R` / `Cmd+Shift+Alt+R`)**:
  - Instant SpeedSearch popup with **Run Test File** / **Debug Test File** (inspects Surefire/Failsafe skip & excludes), customizable **Goals**, **Plugin-Aware Goals**, module **Plugins & Mojos**, **Edit and Run**, **Create Run Configuration**, **New Goal**, and `Delete` shortcut
  - **Run Anything**: `mh <goal>`
- **Macros & Command Aliases**:
  - Built-in macros: `$moduleName$`, `$class$`, `$classWithMethod$`, `$fullClass$`, `$fullClassWithMethod$`, `$modules$`, `$version$`, plus user-defined aliases
- **Terminal Execution**:
  - **Open Terminal at Current Maven Module Path**
  - Optional integrated terminal mode (`runInTerminal = true`) supporting `mvn` or `mvnd`. Projects using Maven Wrapper (`./mvnw`) work out-of-the-box via OpenIDEA's built-in Maven runner (`runInTerminal = false`).
  - Unlinked standalone `pom-*.xml` files (with no linked `pom.xml` in the same directory) require **Run goals in integrated terminal** (`runInTerminal = true`) on OpenIDEA `v0.1.61`, since OpenIDEA's built-in Maven runner requires a linked Maven module in the project model.

## Capabilities & Permissions

Review these permissions before installing. OpenIDEA enforces each capability at the host boundary:

| Capability | Requirement | Purpose |
| :--- | :--- | :--- |
| `project.write` | Required | Modifies non-open `pom.xml` files when you click **Exclude** or **Remove Dependency** in Dependency Analyzer. |
| `editor.write` | Required | Applies shared-undo edits when excluding or removing dependencies in an open `pom.xml` editor. |
| `build.run` | Required | Runs Maven goals, Debug builds, **Run/Debug Test File**, and **Reimport** through OpenIDEA's built-in Maven runner (including `./mvnw` projects). |
| `ide.commands` | Optional | Invokes `terminal.openAt` only when you trigger **Open Terminal at Current Maven Module Path**. |
| `agents` | Optional | Starts an OpenIDEA agent task prefilled with Maven dependency conflict details only when you click **Ask Agent** in Dependency Analyzer (falls back to copying the prompt to the clipboard if unavailable). |
| `process:mvn` | Optional | Spawns `mvn` in an interactive terminal session only when `runInTerminal = true` and **Terminal executable** is set to `mvn`. |
| `process:mvnd` | Optional | Spawns `mvnd` in an interactive terminal session only when `runInTerminal = true` and **Terminal executable** is set to `mvnd`. |
| `project.read` | Required | Reads `pom.xml` files, module directories, and Java/Kotlin source files for dependency analysis and macro expansion. |
| `editor.read` | Required | Reads active Java/Kotlin/`pom.xml` editor content and caret position (for method-level test macros). |
| `build.read` | Required | Reads synced Maven modules, dependency trees, conflict nodes, artifact sizes, and declared plugins. |
| `storage` | Required | Persists Analyzer UI toggles, search history, custom goals, plugin-aware goals, and aliases. |
| `events` | Required | Tracks `pom.xml` saves, Maven build sync completions, settings changes, and editor opens. |
| `clipboard` | Required | Copies dependency coordinates (`<groupId>:<artifactId>:<version>`) from Dependency Analyzer. |

> [!NOTE]
> Dependency Analyzer only writes to `pom.xml` when you explicitly choose **Exclude** or **Remove Dependency**. Integrated terminal process grants (`process:mvn`, `process:mvnd`) are optional and remain unused unless **Run goals in integrated terminal** is enabled in settings.

## Build, Test, Validate & Package

Requires Rust nightly with the `wasm32-wasip2` target (`rustup target add wasm32-wasip2 --toolchain nightly`) and the `openidea-plugin` CLI from OpenIDEA `v0.1.61`+:

```bash
cargo +nightly test --lib
cargo +nightly build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/openidea_maven_helper.wasm dist/plugin.wasm
openidea-plugin check .
```

To create a signed `.oiplugin` archive:

```bash
openidea-plugin pack . \
  --key /path/to/publisher.key \
  --publisher ruyimg \
  --out ruyimg.maven-helper-1.1.4.oiplugin
```
