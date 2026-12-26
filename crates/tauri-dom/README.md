# HTML assets for Dawnsight

This private Apache-2.0 crate implements the subset of the `dom_query`
API used by tauri-utils 2.9.3 and tauri-codegen 2.6.3. The workspace
patch redirects that Cargo dependency to this crate. It uses html5ever
for HTML parsing and serialization, with a local tree and fixed predicates
for script and style nodes. It contains no upstream selector engine.

Only use this crate with the locked asset pipeline. It is not a general
CSS query library. An unknown selector stops the build so a new CSP
operation cannot be silently dropped. When changing Tauri, review all
HTML call sites and recheck nonce injection, hashes, the CSP meta tag,
script order and asset serialization before accepting the new lockfile.

Run from the workspace root after installing frontend dependencies.

```sh
cargo test --locked -p dom_query
cargo test --locked -p dawnsight-app --test windows_runtime_gate
bun run check:licenses
```
