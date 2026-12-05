{
  description = "Goldfish compatibility checks and retirement tools";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  outputs =
    { nixpkgs, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forEachSystem = nixpkgs.lib.genAttrs systems;
      packagesFor =
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          inherit (pkgs) lib;
          inherit (pkgs.stdenv) hostPlatform;
          manifest = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package;
          platform =
            if hostPlatform.isDarwin then
              "macosx_10_13_universal2"
            else
              "manylinux_2_28_${hostPlatform.uname.processor}";
          piranhaHashes = {
            aarch64-linux = "sha256-oDgi8TRqNRDQ478ChpBUomj9OZeakgYNM6OqlCUjZFE=";
            x86_64-linux = "sha256-nIHYIOpd+h5x/i3HPko0/QY6fq8yJWHy6s/VkToZMPI=";
            aarch64-darwin = "sha256-kMKQS6h4QLnPNzPgEV7Lexlq7w7gJHRwqWXH0dciEVU=";
          };
          python = pkgs.python312.withPackages (ps: [
            (ps.buildPythonPackage (finalAttrs: {
              pname = "polyglot_piranha";
              version = "0.4.9";
              format = "wheel";
              src = pkgs.fetchPypi {
                inherit (finalAttrs) pname version;
                format = "wheel";
                dist = "cp312";
                python = "cp312";
                abi = "cp312";
                inherit platform;
                hash = piranhaHashes.${system};
              };
              nativeBuildInputs = lib.optionals hostPlatform.isLinux [ pkgs.autoPatchelfHook ];
              buildInputs = lib.optionals hostPlatform.isLinux [ pkgs.stdenv.cc.cc.lib ];
              pythonImportsCheck = [ "polyglot_piranha" ];
            }))
            (ps.buildPythonPackage (finalAttrs: {
              pname = "tomlkit";
              version = "0.15.3";
              format = "wheel";
              src = pkgs.fetchPypi {
                inherit (finalAttrs) pname version;
                format = "wheel";
                dist = "py3";
                python = "py3";
                hash = "sha256-qDzm3jtkjmjdm1CqutrXSbqCPrWLHQJvPAooPEdnqcE=";
              };
              pythonImportsCheck = [ "tomlkit" ];
            }))
          ]);
          runtimeTools = [ pkgs.git pkgs.gh python ];
          buildGoldfish = pkgs.rustPlatform.buildRustPackage;
          common = {
            pname = manifest.name;
            inherit (manifest) version;
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./src ./tests ];
            };
            cargoLock.lockFile = ./Cargo.lock;
            nativeCheckInputs = [ pkgs.git pkgs.bash ];
            meta.mainProgram = "goldfish";
          };
          goldfish = buildGoldfish (common // {
            buildFeatures = [ "github-issues" ];
            nativeBuildInputs = [ pkgs.makeWrapper ];
            nativeCheckInputs = common.nativeCheckInputs ++ [ python ];
            postCheck = ''
              sh tests/removal_prs.sh "$PWD/target/${hostPlatform.rust.cargoShortTarget}/release/goldfish"
            '';
            postFixup = ''
              wrapProgram "$out/bin/goldfish" --prefix PATH : ${lib.makeBinPath runtimeTools}
            '';
          });
        in
        {
          packages = {
            default = goldfish;
          } // lib.optionalAttrs hostPlatform.isLinux {
            release = buildGoldfish (common // {
              buildFeatures = [ "github-issues" ];
              doCheck = false;
              RUSTFLAGS = "-C target-feature=+crt-static -L native=${pkgs.glibc.static}/lib";
              # The GitHub archive must execute outside of a Nix installation.
              postFixup = ''
                readelf -l -d "$out/bin/goldfish" > release-elf.txt
                if grep -Eq 'INTERP|\(NEEDED\)' release-elf.txt; then
                  echo 'Release binary requires dynamic linking' >&2
                  exit 1
                fi
              '';
            });
          };
          checks = {
            default-features = buildGoldfish common;
            all-features = goldfish;
          };
          devShells.default = pkgs.mkShell {
            packages = runtimeTools ++ [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy ];
          };
        };
    in
    {
      packages = forEachSystem (system: (packagesFor system).packages);
      checks = forEachSystem (system: (packagesFor system).checks);
      devShells = forEachSystem (system: (packagesFor system).devShells);
    };
}
