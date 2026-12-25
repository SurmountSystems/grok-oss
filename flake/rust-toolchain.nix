{
  fenix,
  system,
}:
# Match rust-toolchain.toml (channel = "stable", plus clippy and rustfmt).
# Stable is 1.101.0 (4fe83d837 2026-12-22, released 2026-12-24)
# ([Rust 1.101.0](https://blog.rust-lang.org/2026/12/24/Rust-1.101.0/), accessed: 2026-12-24).
# rustup/stable channel: [channel-rust-stable.toml](https://static.rust-lang.org/dist/channel-rust-stable.toml)
# (accessed: 2026-12-24). FOD SRI is channel-rust-stable.toml. When rust-lang
# rewrites the manifest, just ci fails with hash mismatch. Set sha256 to the
# "got:" value from the error. Hash updated 2026-12-24 from channel-rust-stable.toml.
fenix.packages.${system}.fromToolchainFile {
  file = ../rust-toolchain.toml;
  sha256 = "sha256-t1CsQqHaN+T3yycrJ5JtzP14MqXFAuxXBqS7nG4fRB8=";
}
