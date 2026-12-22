{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f system);
      # One system's dev shells and (on x86_64-linux) fuzz kit, which share
      # the toolchain pin and the reference compilers' environment.
      perSystem =
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
          };
          # rust = pkgs.rust-bin.stable.latest.default.override {
          #   extensions = [
          #     "rust-src"
          #     "rust-analyzer"
          #   ];
          # };
          rust = pkgs.rust-bin.selectLatestNightlyWith (
            toolchain:
            toolchain.default.override {
              extensions = [
                "rust-src"
                "rust-analyzer"
              ];
            }
          );
          libPath =
            with pkgs;
            lib.makeLibraryPath [
            ];
          # Grammar-based black-box crash fuzzer for C (MIT); not in nixpkgs.
          tree-crasher-c = pkgs.rustPlatform.buildRustPackage rec {
            pname = "tree-crasher-c";
            version = "0.5.0";
            src = pkgs.fetchCrate {
              inherit pname version;
              hash = "sha256-rr1e+H6enJ7q71dwud4zK+An4HqV2T3ZlvGx3w8raWY=";
            };
            cargoHash = "sha256-n2yReGk8vj5TXD59scM4CjPsdHF/HtW+snzNe1iSIIg=";
            doCheck = false;
          };
          # Every shell shares these, so each one's REFCC/REFCC_FLAGS is the
          # same reference toolchain (`inputsFrom` would not carry the env).
          shellAttrs = extraInputs: {
            nativeBuildInputs = [
              rust
              pkgs.cargo-insta
              pkgs.python3 # run.py test harness
            ]
            ++ pkgs.lib.optionals pkgs.stdenv.isLinux [ pkgs.mold-unwrapped ]
            ++ extraInputs;
            LD_LIBRARY_PATH = libPath;
          }
          // refEnv;
          # Reference toolchain for run.sh: *unwrapped* gcc, so the NixOS
          # cc-wrapper can't inject hardening/search flags — run.sh owns
          # every setting the reference compiler runs with. The unwrapped
          # compiler knows nothing about libc, so REFCC_FLAGS hands it
          # glibc's headers, crt objects, and dynamic linker explicitly.
          # (The fuzz kit's wrappers set exactly these too.)
          refEnv = pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
            REFCC = "${pkgs.gcc-unwrapped}/bin/gcc";
            REFCC_FLAGS = builtins.concatStringsSep " " [
              "-B${pkgs.glibc}/lib"
              "-L${pkgs.glibc}/lib"
              "-I${pkgs.glibc.dev}/include"
              "-L${pkgs.gcc-unwrapped.lib}/lib" # libgcc_s.so
              # unwrapped binutils for `as`: without -B, gcc falls back to
              # PATH, which lacks `as` in the fuzz kit on hosts without /usr/bin/as.
              "-B${pkgs.binutils-unwrapped}/bin"
              # -fuse-ld=mold resolves ld.mold via -B, not PATH — so the
              # *unwrapped* mold links, not nixpkgs' bintools-wrapper (which
              # injects relro/bindnow hardening and auto-rpaths).
              "-B${pkgs.mold-unwrapped}/bin"
              "-Wl,-dynamic-linker,${pkgs.glibc}/lib/ld-linux-x86-64.so.2"
              "-Wl,-rpath,${pkgs.glibc}/lib"
              "-Wl,-rpath,${pkgs.gcc-unwrapped.lib}/lib"
            ];
            # Second reference for `run_tests.py --matrix`: unwrapped clang,
            # for the same reason as gcc. It takes its resource dir (builtin
            # headers + compiler-rt's sanitizer runtimes) from the wrapper's
            # resource-root, and crtbegin/libgcc from gcc's install dir; libc
            # and mold come exactly as for gcc. The link flags go unused
            # under -fsyntax-only, which clang warns about by default.
            REFCLANG = "${pkgs.llvmPackages_21.clang-unwrapped}/bin/clang";
            REFCLANG_FLAGS = builtins.concatStringsSep " " [
              "-resource-dir=${pkgs.llvmPackages_21.clang}/resource-root"
              "--gcc-install-dir=${pkgs.gcc-unwrapped}/lib/gcc/${pkgs.stdenv.hostPlatform.config}/${pkgs.gcc-unwrapped.version}"
              "-B${pkgs.glibc}/lib"
              "-L${pkgs.glibc}/lib"
              "-isystem ${pkgs.glibc.dev}/include"
              "-L${pkgs.gcc-unwrapped.lib}/lib"
              "-B${pkgs.mold-unwrapped}/bin"
              "-Wl,-dynamic-linker,${pkgs.glibc}/lib/ld-linux-x86-64.so.2"
              "-Wl,-rpath,${pkgs.glibc}/lib"
              "-Wl,-rpath,${pkgs.gcc-unwrapped.lib}/lib"
              "-Wno-unused-command-line-argument"
            ];
          };

          # -- the fuzz kit: everything an unattended run needs, prebuilt --
          # (`nix build .#fuzz-kit`; fuzz/remote.sh copies it to a second
          # machine, which then needs no checkout, cargo, cabal or dev shell)
          inherit (pkgs) lib;
          rustPlatform = pkgs.makeRustPlatform {
            cargo = rust;
            rustc = rust;
          };
          # chellsey exactly as fuzz/fuzz.py builds it (`cargo build --profile
          # fuzz`, debug assertions on), with the dev shell's toolchain. Its
          # tests diff against the dev shell's gcc, so they don't run here.
          chellsey-fuzz = rustPlatform.buildRustPackage {
            pname = "chellsey-fuzz";
            version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./src
              ];
            };
            cargoLock.lockFile = ./Cargo.lock;
            buildType = "fuzz";
            doCheck = false;
            # std's panic locations would otherwise keep the whole toolchain
            # (~2 GiB) in the kit's closure; chellsey's own stay `src/...`,
            # so crash signatures match the dev build's
            env.RUSTFLAGS = "--remap-path-prefix=${rust}=/rust";
            meta.mainProgram = "chellsey";
          };
          # fuzz/gen's generator from its cabal file's dependencies, in the
          # package set the fuzzgen shell's GHC uses (no cabal2nix, so no
          # import-from-derivation). Its test suite is left to `cabal test`.
          fuzz-gen = pkgs.haskell.lib.justStaticExecutables (
            pkgs.haskellPackages.callPackage (
              {
                mkDerivation,
                async,
                base,
                containers,
                directory,
                filepath,
                optparse-applicative,
                prettyprinter,
                process,
                QuickCheck,
                time,
              }:
              mkDerivation {
                pname = "fuzz-gen";
                version = "0.1.0.0";
                src = ./fuzz/gen;
                isLibrary = true;
                isExecutable = true;
                libraryHaskellDepends = [
                  async
                  base
                  containers
                  directory
                  filepath
                  prettyprinter
                  process
                  QuickCheck
                  time
                ];
                executableHaskellDepends = [
                  base
                  containers
                  optparse-applicative
                  prettyprinter
                  QuickCheck
                ];
                doCheck = false;
                license = lib.licenses.free;
                mainProgram = "fuzz-gen";
              }
            ) { }
          );
          # what fuzz.py, run.py, overnight.sh and fuzz-gen shell out to;
          # systemd-run comes from the host (it talks to the host's systemd)
          kitTools = with pkgs; [
            python3
            csmith
            cvise
            tree-crasher-c
            git
            coreutils
            util-linux
            gnused
            gawk
            gnugrep
            findutils
            bash
            rsync
          ];
          kitEnv = refEnv // {
            CHELLSEY_FUZZ_KIT = "1"; # fuzz.py and overnight.sh: no nix develop, cargo or cabal
            # the revision the kit was built from, for its summaries: the git
            # commit, or in a copy fuzz/remote.sh pushed (a path flake, no
            # .git) the PUSHED_REV it wrote there
            CHELLSEY_REV =
              self.rev or self.dirtyRev or (
                if builtins.pathExists ./PUSHED_REV then lib.trim (builtins.readFile ./PUSHED_REV) else "unknown"
              );
            CHELLSEY_FUZZ_SHELL = "1";
            CHELLSEY_BIN = "${chellsey-fuzz}/bin/chellsey";
            FUZZ_GEN_BIN = "${fuzz-gen}/bin/fuzz-gen";
            CSMITH_INCLUDE = "${pkgs.csmith}/include";
          };
          kitScripts = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./run.py
              ./Cargo.toml # run.py reads the crate name
              ./fuzz/fuzz.py
              ./fuzz/overnight.sh
              ./fuzz/recipes
              ./c_test_files # tree-crasher's seeds
            ];
          };
          # mutable state goes to --out / $CHELLSEY_FUZZ_OUT, never the store
          wrapArgs = lib.concatStringsSep " " (
            [
              "--prefix PATH : ${lib.makeBinPath kitTools}"
              "--run 'export CHELLSEY_FUZZ_OUT=\${CHELLSEY_FUZZ_OUT:-$PWD/chellsey-fuzz-out}'"
            ]
            ++ lib.mapAttrsToList (k: v: "--set ${k} ${lib.escapeShellArg v}") kitEnv
          );
          fuzz-kit =
            pkgs.runCommand "chellsey-fuzz-kit"
              {
                nativeBuildInputs = [ pkgs.makeWrapper ];
                buildInputs = [
                  pkgs.python3
                  pkgs.bash
                ];
              }
              ''
                share=$out/share/chellsey-fuzz
                mkdir -p $out/bin $share
                cp -r ${kitScripts}/. $share/
                chmod -R u+w $share
                patchShebangs $share/run.py $share/fuzz/fuzz.py $share/fuzz/overnight.sh
                ln -s ${chellsey-fuzz}/bin/chellsey ${fuzz-gen}/bin/fuzz-gen ${pkgs.rsync}/bin/rsync $out/bin/
                makeWrapper ${pkgs.bash}/bin/bash $out/bin/chellsey-fuzz-overnight \
                  --add-flags $share/fuzz/overnight.sh ${wrapArgs}
                # politely: lowest CPU priority, idle I/O (-t: carry on if
                # the class cannot be set); overnight.sh does this itself
                makeWrapper ${pkgs.coreutils}/bin/nice $out/bin/chellsey-fuzz \
                  --add-flags "-n 19 ${pkgs.util-linux}/bin/ionice -c3 -t ${pkgs.python3}/bin/python3 $share/fuzz/fuzz.py" \
                  ${wrapArgs}
              '';
        in
        {
          packages = {
            inherit chellsey-fuzz fuzz-gen fuzz-kit;
          };
          devShells.default = pkgs.mkShell (shellAttrs [ ]);
          # fuzz/fuzz.py's tools, kept out of the default shell: cvise pulls in LLVM.
          devShells.fuzz = pkgs.mkShell (
            shellAttrs [
              pkgs.cvise
              tree-crasher-c
              pkgs.git
              pkgs.coreutils # timeout(1) in the crash-fuzzing harness
              pkgs.csmith # random-program differential campaign (BSD)
              pkgs.util-linux # prlimit(1): the campaign's per-child memory caps
            ]
            // {
              CHELLSEY_FUZZ_SHELL = "1";
              # csmith.h and the safe-math headers its programs #include.
              # The second reference is REFCLANG (unwrapped, from shellAttrs),
              # so no cc-wrapper hardening such as -fwrapv reaches it.
              CSMITH_INCLUDE = "${pkgs.csmith}/include";
            }
          );
          # fuzz/gen: the Haskell random C program generator (see
          # fuzz/gen/README.md), with the same REFCC/REFCLANG references it
          # calibrates its C model against.
          devShells.fuzzgen = pkgs.mkShell (
            shellAttrs [
              (pkgs.haskellPackages.ghcWithPackages (
                hp: with hp; [
                  QuickCheck
                  prettyprinter
                  async
                  optparse-applicative
                  containers
                  process
                  directory
                  filepath
                ]
              ))
              pkgs.cabal-install
              pkgs.haskell-language-server
              pkgs.hlint
              pkgs.haskellPackages.fourmolu
              pkgs.clang
            ]
            // {
              # The cc-wrapper's hardening flags would change the language
              # clang compiles: "strictoverflow" injects -fwrapv, which makes
              # signed overflow defined and silences UBSan's overflow check.
              hardeningDisable = [ "all" ];
            }
          );
        };
    in
    {
      devShells = forAllSystems (system: (perSystem system).devShells);
      # the kit's references and chellsey's codegen are x86-64 Linux only
      packages = nixpkgs.lib.genAttrs [ "x86_64-linux" ] (system: (perSystem system).packages);
    };
}
