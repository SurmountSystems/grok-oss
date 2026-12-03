{
  fenix,
  system,
}:
# Match rust-toolchain.toml (channel = "stable", plus clippy and rustfmt).
# Stable is 1.100.1 as of 2026-11-27
# (https://blog.rust-lang.org/2026/11/27/Rust-1.100.1/, accessed: 2026-12-03).
# FOD SRI is channel-rust-stable.toml. When rust-lang rewrites the manifest,
# just ci fails with hash mismatch. Set sha256 to the "got:" value from the
# error. Hash updated 2026-12-03 from GitHub Actions run 46972090426
# (drv channel-rust-stable.toml).
fenix.packages.${system}.fromToolchainFile {
  file = ../rust-toolchain.toml;
  sha256 = "sha256-W3A3rtdDaQW5yOvFr5JVTfngRUCKKUqPCPIW/3aH0nM=";
}
