# openidea-maven-helper

JetBrains **Maven Helper** (`7179-mavenhelper` / `krasa/MavenHelper`) ported to OpenIDEA (Plugin API `^1.22`).

## Build & Test

```bash
cargo +nightly test
cargo +nightly build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/openidea_maven_helper.wasm dist/plugin.wasm
```

## Validate

```bash
cargo +nightly run --manifest-path ../.worktrees/feat-plugin-maven-helper-apis/Cargo.toml -p ide-host --bin openidea-plugin -- check .
```
