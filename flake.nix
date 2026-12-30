{
  description = "RUNE media player, image viewer and Nautilus previewer";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      eachSystem = nixpkgs.lib.genAttrs systems;
    in
    {
      packages = eachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          inherit (pkgs) lib;
          manifest = (lib.importTOML ./Cargo.toml).package;
          appId = "io.github.wioletowa.rune";
          plugins = with pkgs.gst_all_1; [
            gstreamer
            gst-plugins-base
            gst-plugins-good
            gst-plugins-bad
            gst-plugins-ugly
            gst-libav
          ];
          player = pkgs.rustPlatform.buildRustPackage {
            pname = manifest.name;
            inherit (manifest) version;
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./src
                ./assets
                ./LICENSE
              ];
            };
            cargoLock.lockFile = ./Cargo.lock;

            nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper ];
            buildInputs = with pkgs; [
              glib
              sdl3
              wayland
              dav1d
              gst_all_1.gstreamer
              gst_all_1.gst-plugins-base
            ];

            preCheck = ''
              export RUNE_FONT=$(find ${pkgs.dejavu_fonts}/share/fonts -name DejaVuSansMono.ttf -print -quit)
              test -f "$RUNE_FONT"
            '';

            postInstall = ''
              install -Dm644 assets/${appId}.desktop "$out/share/applications/${appId}.desktop"
              install -Dm644 assets/${appId}.svg "$out/share/icons/hicolor/scalable/apps/${appId}.svg"
              install -Dm644 LICENSE "$out/share/licenses/rune/LICENSE"
              wrapProgram "$out/bin/rune" \
                --set-default RUNE_FONT "$(find ${pkgs.dejavu_fonts}/share/fonts -name DejaVuSansMono.ttf -print -quit)" \
                --prefix PATH : "${lib.makeBinPath [ pkgs.coreutils pkgs.poppler-utils pkgs.libarchive ]}" \
                --prefix GST_PLUGIN_PATH_1_0 : "${lib.makeSearchPathOutput "lib" "lib/gstreamer-1.0" plugins}"
            '';

            meta = {
              description = "Media player and image viewer with Nautilus preview support";
              homepage = "https://github.com/wioletowa/rune";
              license = lib.licenses.mit;
              mainProgram = "rune";
              platforms = systems;
            };
          };
          rune = pkgs.symlinkJoin {
            inherit (player) pname version meta;
            paths = [ player ];
            postBuild = ''
              mkdir -p "$out/share/dbus-1/services"
              cat > "$out/share/dbus-1/services/org.gnome.NautilusPreviewer.service" <<EOF
              [D-BUS Service]
              Name=org.gnome.NautilusPreviewer
              Exec=$out/bin/rune --preview
              EOF
            '';
          };
        in
        {
          inherit rune;
          default = rune;
        }
      );
    };
}
