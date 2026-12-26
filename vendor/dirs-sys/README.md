# dirs-sys for Dawnsight

Based on the [0.5.0 crate](https://crates.io/crates/dirs-sys/0.5.0) from dirs-dev,
SHA-256 `e01a3366d27ee9890022452ee61b2b63a67e6f13f58900b651ff5665f0bb1fab`.
Dawnsight uses the MIT option. Both upstream license files are preserved.

The only behavioral code edit replaces the extension trait's XDG key lookup
with `user_dir == Some(key)`. No extension trait implementation is included.
The manifest removes the dependency, identifies the patch and disables publication.
Upstream XDG tests are retained. Prefer an upstream release without this dependency
once available, and review platform-specific changes before removing the patch.
