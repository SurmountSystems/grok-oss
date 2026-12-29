# Preserved flake outputs: grok-oss (packages.default / checks / apps.default),
# cargoCheck and openrouter-credentials (checks).
# Also exports src, nativeBuildInputs, buildInputs, commonArgs, cargoArtifacts
# for flake/workspace-quality.nix and flake/workspace-named-test.nix.
{
  pkgs,
  lib,
  craneLib,
  self,
}:
let
  src = lib.cleanSourceWith {
    src = ../.;
    filter =
      path: type:
      let
        base = baseNameOf path;
      in
      # Cargo output directories. A `/crates/` infix would otherwise keep
      # nested `target/` trees in the derivation source.
      base != "target"
      && (
      (craneLib.filterCargoSources path type)
      || lib.hasInfix "/crates/" path
      || lib.hasSuffix "/frontend" path
      || lib.hasSuffix "/frontend/apps" path
      || lib.hasSuffix "/frontend/apps/grok-desktop" path
      || lib.hasInfix "/frontend/apps/grok-desktop/scripts" path
      || lib.hasInfix "/prod/" path
      || lib.hasInfix "/third_party/" path
      || lib.hasInfix "/bin/" path
      || lib.hasInfix "/.config/" path
      || base == "rust-toolchain.toml"
      || base == "clippy.toml"
      || base == "rustfmt.toml"
      || base == "nextest.toml"
      || base == "protoc"
      # Repo-root justfile. Crane's cargo filter drops it; the embedded
      # grep test include_str's this file from the crate directory.
      || base == "justfile"
      );
  };

  nativeBuildInputs =
    with pkgs;
    [
      pkg-config
      protobuf
      cmake
      perl
      makeWrapper
    ]
    ++ lib.optionals stdenv.hostPlatform.isLinux [
      # Faster, leaner final links on Linux (helps free GHA RAM peaks).
      mold
    ];

  buildInputs =
    with pkgs;
    [ openssl ]
    ++ lib.optionals stdenv.hostPlatform.isLinux [
      dbus
      # System libduckdb.so and duckdb.h. Cargo links the shared object.
      # A missing file fails the build. This is not a C++ amalgamation.
      duckdb.lib
      duckdb.dev
    ]
    ++ lib.optionals stdenv.hostPlatform.isDarwin [
      darwin.apple_sdk.frameworks.Security
      darwin.apple_sdk.frameworks.SystemConfiguration
    ];

  # Distro tesseract plus English traineddata. The wrapper sets
  # TESSDATA_PREFIX and refuses to build without eng.traineddata.
  # grok-oss runs this store path via GROK_TESSERACT_BIN. No runtime download.
  # Plan-view OCR of an attached image keeps this bundled binary.
  tesseractEng = pkgs.tesseract5.override { enableLanguages = [ "eng" ]; };

  # tesseract-rs 0.6.0 build.rs downloads Leptonica 1.87.0, Tesseract 5.5.5,
  # and traineddata unless these fixed-output sources are on disk.
  # Feature download pulls reqwest+sha2 to verify those fetches.
  # See https://github.com/cafercangundogdu/tesseract-rs (accessed: 2026-12-02)
  # section Building without network access. The sandbox must not fetch GitHub.
  leptonica1870Src = pkgs.fetchFromGitHub {
    owner = "DanBloomberg";
    repo = "leptonica";
    rev = "1.87.0";
    hash = "sha256-d67gxWmWN3WfSPuHrjpC+emLyQswJbKV7gzm7D4bpI0=";
  };
  tesseract555Src = pkgs.fetchFromGitHub {
    owner = "tesseract-ocr";
    repo = "tesseract";
    rev = "5.5.5";
    # nixpkgs tesseract5 is 5.5.4 (`sha256-ZeQD4jipvKiiqgG3p9KWjl1QbTP0IEv8VMU1jVtBwA8=`).
    # tesseract-rs 0.6.0 still builds 5.5.5.
    hash = "sha256-eK+BDUcwEay7Irev35Byl3YdDuGoYbyRHTe3hulT0H8=";
  };
  # English tessdata 4.1.0 from nixpkgs languages.v4 (same family as tesseractEng).
  # See https://github.com/tesseract-ocr/tessdata (accessed: 2026-12-01).
  tessdataEng = pkgs.fetchurl {
    url = "https://github.com/tesseract-ocr/tessdata/raw/4.1.0/eng.traineddata";
    hash = "sha256-2qDJfWUcGfujsl6BMXzWl+mQjIIICQyUw5BTgcI/wEc=";
  };

  tesseractRsOfflineEnv = {
    TESSERACT_RS_LEPTONICA_SRC = "${leptonica1870Src}";
    TESSERACT_RS_TESSERACT_SRC = "${tesseract555Src}";
    TESSERACT_RS_ENG_TRAINEDDATA = "${tessdataEng}";
    TESSERACT_RS_SKIP_TESSDATA = "1";
    TESSERACT_RS_TESSDATA_LANGUAGES = "eng";
    TESSERACT_EMBED_LANGUAGES = "eng";
  };

  tesseractRsOfflinePreBuild = ''
    export TESSERACT_RS_CACHE_DIR="$NIX_BUILD_TOP/tesseract-rs-cache"
    mkdir -p "$TESSERACT_RS_CACHE_DIR/tessdata"
    cp -f ${tessdataEng} "$TESSERACT_RS_CACHE_DIR/tessdata/eng.traineddata"
    export TESSERACT_RS_LEPTONICA_SRC="${leptonica1870Src}"
    export TESSERACT_RS_TESSERACT_SRC="${tesseract555Src}"
    export TESSERACT_RS_SKIP_TESSDATA=1
    export TESSERACT_RS_TESSDATA_LANGUAGES=eng
    export TESSERACT_EMBED_LANGUAGES=eng
    # The sandbox sets HOME=/homeless-shelter, which does not exist, and
    # xai-grok-tools build.rs installs skill-trees under $HOME. Point HOME
    # at a writable directory in the build tree.
    export HOME="$NIX_BUILD_TOP/home"
    mkdir -p "$HOME"
  '';

  # Linux: prefer mold for links inside pure crane builds.
  moldRustflags = lib.optionalString pkgs.stdenv.hostPlatform.isLinux "-C link-arg=-fuse-ld=mold";

  # 80-core surmount-2 remote package only. mold --threads=80. Do not put
  # these on commonArgs: local/GHA keeps CARGO_BUILD_JOBS = "2". Do not
  # recap link jobs to 32.
  remoteSpeedRustflags = lib.optionalString pkgs.stdenv.hostPlatform.isLinux "-C link-arg=-fuse-ld=mold -C link-arg=-Wl,--threads=80";

  commonArgs = {
    inherit src nativeBuildInputs buildInputs;
    strictDeps = true;
    pname = "grok-oss";
    # tesseract-rs 0.6.0 compiles bundled Leptonica 1.87.0 and Tesseract 5.5.5
    # from the FODs above. English tessdata is copied into the cache dir.
    # Do not enable use-system-tesseract. Plan-view GROK_TESSERACT_BIN stays.
    TESSERACT_RS_LEPTONICA_SRC = tesseractRsOfflineEnv.TESSERACT_RS_LEPTONICA_SRC;
    TESSERACT_RS_TESSERACT_SRC = tesseractRsOfflineEnv.TESSERACT_RS_TESSERACT_SRC;
    TESSERACT_RS_ENG_TRAINEDDATA = tesseractRsOfflineEnv.TESSERACT_RS_ENG_TRAINEDDATA;
    TESSERACT_RS_SKIP_TESSDATA = tesseractRsOfflineEnv.TESSERACT_RS_SKIP_TESSDATA;
    TESSERACT_RS_TESSDATA_LANGUAGES = tesseractRsOfflineEnv.TESSERACT_RS_TESSDATA_LANGUAGES;
    TESSERACT_EMBED_LANGUAGES = tesseractRsOfflineEnv.TESSERACT_EMBED_LANGUAGES;
    preBuild = tesseractRsOfflinePreBuild;
    version =
      (craneLib.crateNameFromCargoToml {
        cargoToml = ../crates/codegen/xai-grok-pager-bin/Cargo.toml;
      }).version;
    PROTOC = "${pkgs.protobuf}/bin/protoc";
    OPENSSL_NO_VENDOR = "1";
    # libduckdb-sys names. Empty off Linux so the build script treats them as unset.
    DUCKDB_LIB_DIR = lib.optionalString pkgs.stdenv.hostPlatform.isLinux "${pkgs.duckdb.lib}/lib";
    DUCKDB_INCLUDE_DIR = lib.optionalString pkgs.stdenv.hostPlatform.isLinux "${pkgs.duckdb.dev}/include";
    # path: trees have no git rev. Read the snapshot stamp when present.
    GROK_GIT_SHA =
      if builtins.pathExists ../.grok-git-sha then
        lib.strings.trim (builtins.readFile ../.grok-git-sha)
      else
        self.shortRev or self.dirtyShortRev or "unknown";
    # Cap cargo fan-out inside the pure sandbox (free GHA ~16GB).
    CARGO_BUILD_JOBS = "2";
    RUSTFLAGS = moldRustflags;
  };

  # Deps stubs do not need the pager build-id. GROK_GIT_SHA from
  # dirtyShortRev would bust this drv on any dirty tree. grok-oss
  # keeps it (pager build.rs). grok-oss-remote-bin drops it so a SHA
  # change does not recompile rustc; grok-oss-remote sets
  # GROK_INSTALLED_GIT_SHA on the wrapper.
  cargoArtifacts = craneLib.buildDepsOnly (
    (lib.removeAttrs commonArgs [ "GROK_GIT_SHA" ])
    // {
      cargoExtraArgs = "-p xai-grok-pager-bin";
    }
  );

  grok-oss = craneLib.buildPackage (
    commonArgs
    // {
      inherit cargoArtifacts;
      cargoExtraArgs = "-p xai-grok-pager-bin";
      postInstall = ''
        if [ ! -f ${tesseractEng}/share/tessdata/eng.traineddata ]; then
          echo "grok-oss: eng.traineddata missing from the bundled tesseract" >&2
          exit 1
        fi
        wrapProgram $out/bin/grok-oss \
          --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath buildInputs} \
          --set GROK_TESSERACT_BIN ${tesseractEng}/bin/tesseract \
          --set TESSDATA_PREFIX ${tesseractEng}/share/tessdata
      '';
      meta = {
        description = "Unofficial open-source Grok Build coding agent (Surmount fork)";
        homepage = "https://github.com/SurmountSystems/grok-oss";
        license = lib.licenses.asl20;
        mainProgram = "grok-oss";
      };
    }
  );

  # Remote 80-core package for surmount-2 (nproc = 80). commonArgs keeps
  # CARGO_BUILD_JOBS = "2" for the local/GHA package sandbox; only these two
  # derivations override it. surmount-remote pins them to the remote builder.
  # Incremental off, 80 codegen units, LTO off, opt-level 3, trim-paths all,
  # and mold --threads=80 are on both remote drvs.
  # Skip crane checkPhase only on grok-oss-remote-bin. Strip symbols on both
  # remote compile drvs so cargoArtifactsRemote fingerprints match
  # grok-oss-remote-bin (fingerprint log: rustc -C strip=symbols 1345 times
  # on third-party crates after unpacking deps that lacked STRIP). Local
  # grok-oss stays default check and default strip (none). CARGO_BUILD_JOBS=80
  # is at least half of 80 cores; codegen-units, mold threads, and
  # enableParallelBuilding also fan out. One-core utilization on this builder
  # is a failure mode.
  cargoArtifactsRemote = craneLib.buildDepsOnly (
    (lib.removeAttrs commonArgs [ "GROK_GIT_SHA" ])
    // {
      cargoExtraArgs = "-p xai-grok-pager-bin";
      pnameSuffix = "-deps-remote";
      preferLocalBuild = false;
      requiredSystemFeatures = [
        "big-parallel"
        "surmount-remote"
      ];
      enableParallelBuilding = true;
      CARGO_BUILD_JOBS = "80";
      CARGO_INCREMENTAL = "0";
      CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "80";
      CARGO_PROFILE_RELEASE_LTO = "off";
      CARGO_PROFILE_RELEASE_OPT_LEVEL = "3";
      CARGO_PROFILE_RELEASE_INCREMENTAL = "false";
      CARGO_PROFILE_RELEASE_TRIM_PATHS = "all";
      CARGO_PROFILE_RELEASE_STRIP = "symbols";
      MOLD_JOBS = "80";
      RUSTFLAGS = remoteSpeedRustflags;
    }
  );

  grok-oss-remote-bin = craneLib.buildPackage (
    (lib.removeAttrs commonArgs [ "GROK_GIT_SHA" ])
    // {
      cargoArtifacts = cargoArtifactsRemote;
      cargoExtraArgs = "-p xai-grok-pager-bin";
      preferLocalBuild = false;
      requiredSystemFeatures = [
        "big-parallel"
        "surmount-remote"
      ];
      enableParallelBuilding = true;
      CARGO_BUILD_JOBS = "80";
      doCheck = false;
      CARGO_INCREMENTAL = "0";
      CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "80";
      CARGO_PROFILE_RELEASE_LTO = "off";
      CARGO_PROFILE_RELEASE_OPT_LEVEL = "3";
      CARGO_PROFILE_RELEASE_INCREMENTAL = "false";
      CARGO_PROFILE_RELEASE_TRIM_PATHS = "all";
      CARGO_PROFILE_RELEASE_STRIP = "symbols";
      MOLD_JOBS = "80";
      RUSTFLAGS = remoteSpeedRustflags;
      meta = {
        description = "Unofficial open-source Grok Build coding agent (Surmount fork)";
        homepage = "https://github.com/SurmountSystems/grok-oss";
        license = lib.licenses.asl20;
        mainProgram = "grok-oss";
      };
    }
  );

  # Thin wrapper only. GROK_GIT_SHA must not enter rustc env on
  # grok-oss-remote-bin; a SHA change rebuilds this drv, not rustc.
  grok-oss-remote = pkgs.runCommand "grok-oss-${commonArgs.version}" {
    nativeBuildInputs = [ pkgs.makeWrapper ];
    GROK_GIT_SHA = commonArgs.GROK_GIT_SHA;
    passthru = {
      unwrapped = grok-oss-remote-bin;
    };
    meta = {
      description = "Unofficial open-source Grok Build coding agent (Surmount fork)";
      homepage = "https://github.com/SurmountSystems/grok-oss";
      license = lib.licenses.asl20;
      mainProgram = "grok-oss";
    };
  } ''
    if [ ! -f ${tesseractEng}/share/tessdata/eng.traineddata ]; then
      echo "grok-oss: eng.traineddata missing from the bundled tesseract" >&2
      exit 1
    fi
    mkdir -p $out/bin
    ln -s ${grok-oss-remote-bin}/bin/grok-oss $out/bin/.grok-oss-wrapped
    makeWrapper ${grok-oss-remote-bin}/bin/grok-oss $out/bin/grok-oss \
      --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath buildInputs} \
      --set GROK_TESSERACT_BIN ${tesseractEng}/bin/tesseract \
      --set TESSDATA_PREFIX ${tesseractEng}/share/tessdata \
      --set GROK_INSTALLED_GIT_SHA ${lib.escapeShellArg commonArgs.GROK_GIT_SHA}
  '';

  cargoCheck = craneLib.mkCargoDerivation (
    commonArgs
    // {
      inherit cargoArtifacts;
      pnameSuffix = "-check";
      buildPhaseCargoCommand = "cargoWithProfile check -p xai-grok-pager-bin --locked";
    }
  );

  openrouter-credentials = craneLib.cargoTest (
    commonArgs
    // {
      inherit cargoArtifacts;
      cargoExtraArgs = "-p xai-grok-shell";
      cargoTestExtraArgs = "--test openrouter_credentials";
      preCheck = ''
        export LD_LIBRARY_PATH="${lib.makeLibraryPath buildInputs}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
      '';
    }
  );
in
{
  inherit
    src
    nativeBuildInputs
    buildInputs
    commonArgs
    cargoArtifacts
    grok-oss
    cargoArtifactsRemote
    grok-oss-remote-bin
    grok-oss-remote
    cargoCheck
    openrouter-credentials
    ;
}
