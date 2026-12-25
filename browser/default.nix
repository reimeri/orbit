{ pkgs, cef }:
let
  wrapper = pkgs.stdenv.mkDerivation {
    pname = "radar-cef-wrapper";
    inherit (cef) version;
    src = cef;
    nativeBuildInputs = [ pkgs.cmake pkgs.ninja ];
    installPhase = ''mkdir -p "$out/lib"; cp libcef_dll_wrapper/libcef_dll_wrapper.a "$out/lib/"'';
  };
in pkgs.stdenv.mkDerivation {
  pname = "radar-browser";
  inherit (cef) version;
  src = ./.;
  dontUnpack = true;
  buildInputs = [ pkgs.nlohmann_json pkgs.libpng ];
  buildPhase = ''
    $CXX -x c++ -std=c++20 -O2 -I${cef} "$src/host.cc" -x none \
      ${wrapper}/lib/libcef_dll_wrapper.a -L${cef}/Release -lcef -lpng -pthread -ldl \
      -Wl,-rpath,'$ORIGIN' -o radar-browser
  '';
  installPhase = ''
    mkdir -p "$out/libexec/radar"
    cp radar-browser "$out/libexec/radar/"
    ln -s ${cef}/Release/* ${cef}/Resources/* "$out/libexec/radar/"
    install -Dm644 ${cef}/LICENSE.txt "$out/share/licenses/radar-browser/CEF.txt"
    install -Dm644 ${cef}/CREDITS.html "$out/share/licenses/radar-browser/CREDITS.html"
  '';
}
