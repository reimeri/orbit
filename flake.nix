{
  description = "Orbit — native Wayland Rust/iced harness";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      lib = pkgs.lib;
      lintPython = pkgs.python3.withPackages (ps: [ ps.tree-sitter ] ++ (with ps.tree-sitter-grammars; [
        tree-sitter-bash tree-sitter-c tree-sitter-cpp tree-sitter-javascript
        tree-sitter-python tree-sitter-rust
      ]));
      runtimeLibraries = with pkgs; [ wayland libxkbcommon vulkan-loader libGL fontconfig ];
      runtimePath = lib.makeLibraryPath runtimeLibraries;
      testVulkanIcd = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";
      fontConfig = pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; };
      mediaTools = pkgs.runCommand "orbit-media-tools" { } ''
        mkdir -p "$out/bin"
        ln -s ${pkgs.pipewire}/bin/pw-record "$out/bin/"
        ln -s ${pkgs.pipewire}/bin/pw-play "$out/bin/"
        ln -s ${pkgs.ffmpeg-headless}/bin/ffmpeg "$out/bin/"
        ln -s ${pkgs.ffmpeg-headless}/bin/ffprobe "$out/bin/"
        ln -s ${pkgs.coreutils}/bin/timeout "$out/bin/"
      '';
      enDictionary = pkgs.hunspellDicts.en_US;
      spellingData = pkgs.runCommand "orbit-dictionaries" { } ''
        mkdir -p "$out"
        cp ${enDictionary}/share/hunspell/en_US.{aff,dic} "$out/"
        cp ${enDictionary}/share/doc/*.txt "$out/"
      '';
      patchedQuickjs = import ./patches/quickjs { inherit pkgs; };
      patchedWinit = import ./patches/winit { inherit pkgs; };
      patchedCmark = import ./patches/pulldown-cmark { inherit pkgs; };
      patchedCosmicText = import ./patches/cosmic-text { inherit pkgs; };
      patchedIcedGraphics = import ./patches/iced-graphics { inherit pkgs; };
      patchedCryoglyph = import ./patches/cryoglyph { inherit pkgs; };
      patchedIcedWgpu = import ./patches/iced-wgpu { inherit pkgs; };
      patchedIcedWinit = import ./patches/iced-winit { inherit pkgs; };
      patchedIcedRuntime = import ./patches/iced-runtime { inherit pkgs; };
      patchedIcedWidget = import ./patches/iced-widget { inherit pkgs; };
      # Never copy target/ or session assets into Nix builds.
      manifests = [
        ./Cargo.toml ./Cargo.lock ./.cargo
        ./crates/orbit-app/Cargo.toml ./crates/orbit-core/Cargo.toml
      ];
      cargoSource = files: withPatches (lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions (manifests ++ files);
      });
      # The same generated Cargo path is used by package and formatting checks.
      # Upstream source stays in the Nix store, never in the tracked project.
      withPatches = source: pkgs.runCommand "orbit-source" { } ''
        cp -R ${source} "$out"
        chmod u+w "$out"
        mkdir "$out/.build-deps"
        ln -s ${patchedWinit} "$out/.build-deps/winit"
        ln -s ${patchedCmark} "$out/.build-deps/pulldown-cmark"
        ln -s ${patchedIcedWinit} "$out/.build-deps/iced-winit"
        ln -s ${patchedIcedRuntime} "$out/.build-deps/iced-runtime"
        ln -s ${patchedIcedWidget} "$out/.build-deps/iced-widget"
        ln -s ${patchedCosmicText} "$out/.build-deps/cosmic-text"
        ln -s ${patchedIcedGraphics} "$out/.build-deps/iced-graphics"
        ln -s ${patchedCryoglyph} "$out/.build-deps/cryoglyph"
        ln -s ${patchedIcedWgpu} "$out/.build-deps/iced-wgpu"
        ln -s ${patchedQuickjs.sys} "$out/.build-deps/rquickjs-sys"
        ln -s ${patchedQuickjs.core} "$out/.build-deps/rquickjs-core"
      '';
      src = cargoSource [ ./crates ];
      cef = (pkgs.cef-binary.override {
        version = "158.0.7";
        gitRevision = "8900448";
        chromiumVersion = "158.0.8127.108";
        srcHashes.${system} = "sha256-wwANHEBdCD7MhgeQihwhGh6gacIIoSneMtH99GI4EIU=";
      }).overrideAttrs (old: {
        # CEF no longer ships separate ANGLE libraries for nixpkgs to patch.
        installPhase = lib.concatStringsSep "\n" (builtins.filter
          (line: !lib.hasSuffix "/libEGL.so" line && !lib.hasSuffix "/libGLESv2.so" line)
          (lib.splitString "\n" old.installPhase));
      });
      browser = import ./browser { inherit pkgs cef; };
      desktopItem = pkgs.makeDesktopItem {
        name = "orbit";
        desktopName = "Orbit";
        icon = "orbit";
        comment = "Native Wayland AI coding harness";
        exec = "orbit";
        terminal = false;
        categories = [ "Development" ];
      };
      rustArgs = {
        version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
        cargoLock.lockFile = ./Cargo.lock;
        strictDeps = true;
        nativeBuildInputs = with pkgs; [ pkg-config mold makeWrapper ];
        buildInputs = runtimeLibraries ++ [ pkgs.sqlite pkgs.zstd ];
      };
      # Cache both dependency graphs: workspace tests enable extra features
      # (notably tokio/test-util) that the shipped binary must not enable.
      rustDeps = pkgs.rustPlatform.buildRustPackage (rustArgs // {
        pname = "orbit-deps";
        src = cargoSource [ ];
        preBuild = ''
          mkdir -p crates/{orbit-app,orbit-core}/src
          echo 'fn main() {}' > crates/orbit-app/src/main.rs
          touch crates/orbit-core/src/lib.rs
        '';
        cargoTestFlags = [ "--workspace" "--no-run" ];
        installPhase = ''
          # Never let Cargo reuse the placeholder crates, even with Nix mtimes.
          cargo clean --offline -p orbit -p orbit-core --release --target ${pkgs.stdenv.hostPlatform.rust.rustcTarget}
          mv target "$out"
        '';
        dontFixup = true;
      });
      # The vendor hook copies sources with fresh timestamps. Keep all cached
      # artifacts equally fresh so build scripts stay up to date.
      restore = layers: ''
        mkdir target
        for layer in ${lib.escapeShellArgs layers}; do
          cp -R --reflink=auto "$layer/." target
          chmod -R u+w target
        done
        find target -exec touch -r target {} +
      '';
      # Match cargoBuildHook even in test-only builds that skip the build phase.
      cachedRustArgs = rustArgs // { CARGO_PROFILE_RELEASE_STRIP = "false"; };

      # Resolve through the app manifest to preserve Cargo's feature unification.
      # Test builds also cache core's test executables, but never the dummy app.
      coreArtifacts = testFlags:
        let testing = testFlags != null;
        in pkgs.rustPlatform.buildRustPackage (cachedRustArgs // {
          pname = "orbit-core-artifacts";
          # The performance example imports app code; build examples with the real app.
          src = cargoSource ([ ./crates/orbit-core/src ] ++ lib.optional testing ./crates/orbit-core/tests);
          preConfigure = restore [ rustDeps ] + ''
            mkdir -p crates/orbit-app/src
            echo 'fn main() {}' > crates/orbit-app/src/main.rs
          '';
          dontBuild = testing;
          doCheck = testing;
          cargoTestFlags = lib.optionals testing (testFlags ++ [ "--no-run" ]);
          installPhase = ''
            cargo clean --offline -p orbit --release --target ${pkgs.stdenv.hostPlatform.rust.rustcTarget}
            # Store only the delta, not another copy of all compiled dependencies.
            ${pkgs.rsync}/bin/rsync -rcE --compare-dest=${rustDeps} target/ "$out/"
          '';
          dontFixup = true;
        });

      quickjsCheck = pkgs.runCommandCC "orbit-quickjs-bytecode" {
        nativeBuildInputs = [ pkgs.valgrind ];
      } ''
        mkdir -p .build-deps patches/quickjs scripts
        ln -s ${patchedQuickjs.sys} .build-deps/rquickjs-sys
        ln -s ${./patches/quickjs/bytecode-lifetime.c} patches/quickjs/bytecode-lifetime.c
        ln -s ${./scripts/check-quickjs-memory.sh} scripts/check-quickjs-memory.sh
        bash scripts/check-quickjs-memory.sh
        touch "$out"
      '';

      workspaceTests = extraFlags:
        let testFlags = [ "--workspace" ] ++ extraFlags;
        in pkgs.rustPlatform.buildRustPackage (cachedRustArgs // {
          pname = "orbit-tests";
          inherit src;
          dontBuild = true;
          preConfigure = restore [ rustDeps (coreArtifacts testFlags) ];
          # Rendered unit tests need fonts inside the build sandbox too, not only
          # in the development shell and installed wrapper.
          FONTCONFIG_FILE = fontConfig;
          doCheck = true;
          nativeCheckInputs = [ pkgs.git pkgs.valgrind pkgs.dbus pkgs.mesa ];
          ORBIT_TEST_VULKAN_ICD = testVulkanIcd;
          ORBIT_MEDIA_TOOLS = "${mediaTools}/bin";
          ORBIT_PDF_TOOLS = "${pkgs.poppler-utils}/bin";
          ORBIT_DICTIONARY_DIR = spellingData;
          ORBIT_TEST_DICTIONARY_DIR = spellingData;
          preCheck = ''
            export VK_DRIVER_FILES="$ORBIT_TEST_VULKAN_ICD"
            unset VK_ICD_FILENAMES
            export WGPU_BACKEND=vulkan ICED_BACKEND=wgpu MESA_SHADER_CACHE_DISABLE=true
            export LD_LIBRARY_PATH="${runtimePath}:''${LD_LIBRARY_PATH:-}"
          '';
          postCheck = ''
            # Match cargoCheckHook's compiler environment so Cargo can reuse the test binary.
            CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="${pkgs.bash}/bin/bash ${./scripts/check-quickjs-memory.sh}" \
              ${pkgs.rust.envVars.setEnv} cargo test --locked --offline --release \
                --target ${pkgs.stdenv.hostPlatform.rust.rustcTarget} \
                ${lib.escapeShellArgs testFlags} --test quickjs_lifetime -- --test-threads=1
          '';
          cargoTestFlags = testFlags;
          installPhase = "touch $out";
          dontFixup = true;
        });

      orbit = pkgs.rustPlatform.buildRustPackage (rustArgs // {
        pname = "orbit";
        src = cargoSource [
          ./crates/orbit-core/src ./crates/orbit-app/src
          ./scripts/smoke-wayland.sh ./scripts/test-renderer.sh
        ];
        preBuild = restore [ rustDeps (coreArtifacts null) ];
        doCheck = false;
        ORBIT_TEST_VULKAN_ICD = testVulkanIcd;
        doInstallCheck = true;
        nativeInstallCheckInputs = [ pkgs.weston ];
        postInstall = ''
          install -Dm644 -t "$out/share/licenses/orbit/katex" ${./docs/licenses/katex}/*.txt
          mkdir -p "$out/share/applications" "$out/share/orbit/dictionaries"
          cp -r ${spellingData}/. "$out/share/orbit/dictionaries/"
          cp ${desktopItem}/share/applications/* "$out/share/applications/"
          for size in 16 32 48 64 128 256 512; do
            dir="$out/share/icons/hicolor/''${size}x$size/apps"
            mkdir -p "$dir"
            ${pkgs.imagemagick}/bin/magick ${./assets/icon/orbit.png} -resize "''${size}x$size" -strip "$dir/orbit.png"
          done
        '';
        postFixup = ''
          wrapProgram "$out/bin/orbit" \
            --set ORBIT_MEDIA_TOOLS "${mediaTools}/bin" \
            --set ORBIT_PDF_TOOLS "${pkgs.poppler-utils}/bin" \
            --set ORBIT_BROWSER_HOST "${browser}/libexec/orbit/orbit-browser" \
            --prefix LD_LIBRARY_PATH : ${runtimePath} \
            --prefix PATH : ${lib.makeBinPath [ pkgs.git pkgs.xdg-utils pkgs.gtk3 ]} \
            --set-default ORBIT_DICTIONARY_DIR "$out/share/orbit/dictionaries" \
            --set-default FONTCONFIG_FILE ${fontConfig}
        '';
        installCheckPhase = ''
          runHook preInstallCheck
          bash scripts/smoke-wayland.sh "$out/bin/orbit"
          runHook postInstallCheck
        '';
        meta = {
          description = "Orbit native Wayland coding harness";
          mainProgram = "orbit";
          platforms = [ system ];
        };
      });
      formatting = pkgs.runCommand "orbit-formatting" {
        nativeBuildInputs = with pkgs; [ cargo rustfmt ];
      } ''
        cargo fmt --manifest-path ${src}/Cargo.toml --all --check
        touch "$out"
      '';
    in {
      packages.${system} = {
        default = orbit;
        inherit orbit browser;
        quickjs-check = quickjsCheck;
        # Keep dependencies optimized; only lower optimization for our test code.
        test-check = pkgs.runCommand "orbit-test-check" {
          checks = [ quickjsCheck (workspaceTests [
            "--config=profile.release.package.orbit.opt-level=0"
            "--config=profile.release.package.orbit-core.opt-level=0"
          ]) ];
        } "touch $out";
        release-check = pkgs.runCommand "orbit-release-check" {
          checks = [ formatting quickjsCheck (workspaceTests [ ]) ];
        } ''
          ln -s ${orbit} "$out"
        '';
        # Only inputs, not Nix-linked executables: the AppImage is linked on Ubuntu.
        appimage-inputs = pkgs.runCommand "orbit-appimage-inputs" { } ''
          mkdir -p "$out"
          ln -s ${src} "$out/source"
          ln -s ${cef.src} "$out/cef.tar.bz2"
          ln -s ${spellingData} "$out/dictionaries"
          ln -s ${desktopItem}/share/applications/orbit.desktop "$out/orbit.desktop"
          ${pkgs.imagemagick}/bin/magick ${./assets/icon/orbit.png} -resize 512x512 -strip "$out/orbit.png"
          echo ${pkgs.rustc.version} > "$out/rust-version"
          ln -s ${pkgs.fetchurl {
            url = "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64";
            hash = "sha256-L8qLRDySUQ8Ug6iD9gBhrQm0a5eLJjHIB82HOkfsJg0=";
          }} "$out/runtime"
        '';
      };
      apps.${system}.default = {
        type = "app";
        program = "${orbit}/bin/orbit";
      };
      checks.${system} = {
        package = orbit; # Includes the installed Wayland smoke test.
        inherit formatting;
      };
      devShells.${system} = {
        lint = pkgs.mkShellNoCC {
          packages = [ lintPython pkgs.git pkgs.just ];
        };
        default = pkgs.mkShell {
          packages = with pkgs; [
            lintPython
            dbus
            rustc cargo cargo-edit rustfmt clippy rust-analyzer
            pkg-config mold git just time xdg-utils (lib.getBin gtk3) valgrind
            weston wayland-utils
            imagemagick
          ];
          inherit (rustArgs) buildInputs;
          LD_LIBRARY_PATH = runtimePath;
          FONTCONFIG_FILE = fontConfig;
          # Expose the test driver path, but do not select it for cargo run/the app.
          ORBIT_TEST_VULKAN_ICD = testVulkanIcd;
          ORBIT_MEDIA_TOOLS = "${mediaTools}/bin";
          ORBIT_PDF_TOOLS = "${pkgs.poppler-utils}/bin";
          ORBIT_DICTIONARY_DIR = spellingData;
          ORBIT_TEST_DICTIONARY_DIR = spellingData;
          ORBIT_BROWSER_HOST = "${browser}/libexec/orbit/orbit-browser";
          RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
          shellHook = ''
            # Outside NixOS the host's Vulkan manifests can reference libraries
            # the Nix loader cannot find. Add Mesa's absolute paths, not Lavapipe.
            if [[ ! -d /run/opengl-driver &&
                  -z "''${VK_DRIVER_FILES:-}" && -z "''${VK_ICD_FILENAMES:-}" &&
                  -z "''${VK_ADD_DRIVER_FILES:-}" ]]; then
              for icd in ${pkgs.mesa}/share/vulkan/icd.d/*.json; do
                [[ "$icd" == "$ORBIT_TEST_VULKAN_ICD" ]] && continue
                VK_ADD_DRIVER_FILES="''${VK_ADD_DRIVER_FILES:+$VK_ADD_DRIVER_FILES:}$icd"
              done
              export VK_ADD_DRIVER_FILES
              unset icd
            fi

            # CEF's ANGLE backend needs EGL vendor discovery independently of Vulkan.
            if [[ ! -d /run/opengl-driver &&
                  -z "''${__EGL_VENDOR_LIBRARY_DIRS:-}" && -z "''${__EGL_VENDOR_LIBRARY_FILENAMES:-}" ]]; then
              export __EGL_VENDOR_LIBRARY_DIRS="/etc/glvnd/egl_vendor.d:/usr/share/glvnd/egl_vendor.d:${pkgs.mesa}/share/glvnd/egl_vendor.d"
            fi

            # Locate this checkout even when entering from a package subdirectory.
            root="$PWD"
            while [[ ! -f "$root/patches/winit/default.nix" ]]; do
              if [[ "$root" == / ]]; then
                echo "Enter nix develop from the Orbit checkout to prepare its patched dependencies." >&2
                exit 1
              fi
              root="$(dirname "$root")"
            done
            mkdir -p "$root/.build-deps" &&
              ln -sfnT ${patchedWinit} "$root/.build-deps/winit" &&
              ln -sfnT ${patchedCmark} "$root/.build-deps/pulldown-cmark" &&
              ln -sfnT ${patchedIcedWinit} "$root/.build-deps/iced-winit" &&
              ln -sfnT ${patchedIcedRuntime} "$root/.build-deps/iced-runtime" &&
              ln -sfnT ${patchedIcedWidget} "$root/.build-deps/iced-widget" &&
              ln -sfnT ${patchedCosmicText} "$root/.build-deps/cosmic-text" &&
              ln -sfnT ${patchedIcedGraphics} "$root/.build-deps/iced-graphics" &&
              ln -sfnT ${patchedCryoglyph} "$root/.build-deps/cryoglyph" &&
              ln -sfnT ${patchedIcedWgpu} "$root/.build-deps/iced-wgpu" &&
              ln -sfnT ${patchedQuickjs.sys} "$root/.build-deps/rquickjs-sys" &&
              ln -sfnT ${patchedQuickjs.core} "$root/.build-deps/rquickjs-core" || {
                echo "Could not prepare .build-deps. Check checkout permissions and re-enter nix develop." >&2
                exit 1
              }
          '';
        };
      };
    };
}
