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
    in
    {
      devShells = forAllSystems (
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
          # Reference toolchain for run.sh: *unwrapped* gcc, so the NixOS
          # cc-wrapper can't inject hardening/search flags — run.sh owns
          # every setting the reference compiler runs with. The unwrapped
          # compiler knows nothing about libc, so REFCC_FLAGS hands it
          # glibc's headers, crt objects, and dynamic linker explicitly.
          // pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
            REFCC = "${pkgs.gcc-unwrapped}/bin/gcc";
            REFCC_FLAGS = builtins.concatStringsSep " " [
              "-B${pkgs.glibc}/lib"
              "-L${pkgs.glibc}/lib"
              "-I${pkgs.glibc.dev}/include"
              "-L${pkgs.gcc-unwrapped.lib}/lib" # libgcc_s.so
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
        in
        {
          default = pkgs.mkShell (shellAttrs [ ]);
          # fuzz/fuzz.py's tools, kept out of the default shell: cvise pulls in LLVM.
          fuzz = pkgs.mkShell (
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
          fuzzgen = pkgs.mkShell (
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
        }
      );
    };
}
