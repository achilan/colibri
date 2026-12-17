#!/bin/bash
# Publica una versión de Colibrí: compila, firma, crea el DMG y el paquete
# de actualización, sube los cambios y crea la release en GitHub.
#
#   scripts/release.sh 0.3.0 "Qué cambia en esta versión"
#
# Necesita la clave de firma de actualizaciones (por defecto en
# ~/.tauri/colibri.key; nunca debe subirse al repositorio) y `gh` con sesión.
set -euo pipefail

VERSION="${1:?indica la versión, por ejemplo 0.3.0}"
NOTES="${2:?indica las notas de la versión}"
KEY="${COLIBRI_UPDATER_KEY:-$HOME/.tauri/colibri.key}"
REPO="achilan/colibri"
cd "$(dirname "$0")/.."

[ -f "$KEY" ] || { echo "No encuentro la clave de firma en $KEY"; exit 1; }
if gh release view "v$VERSION" --repo "$REPO" >/dev/null 2>&1; then
  echo "La versión $VERSION ya está publicada."; exit 1
fi

echo "==> Versión $VERSION"
python3 - "$VERSION" <<'PY'
import json, re, sys
v = sys.argv[1]
for p in ["Cargo.toml", "app/src-tauri/Cargo.toml"]:
    s = open(p).read()
    s = re.sub(r'(?m)^version = "[^"]+"', f'version = "{v}"', s, count=1)
    open(p, "w").write(s)
for p in ["app/src-tauri/tauri.conf.json", "app/package.json"]:
    d = json.load(open(p)); d["version"] = v
    open(p, "w").write(json.dumps(d, indent=2, ensure_ascii=False) + "\n")
PY

echo "==> Pruebas"
cargo test -p colibri --quiet

echo "==> Compilando la app"
export TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${COLIBRI_UPDATER_KEY_PASSWORD:-}"
(cd app && npm install --no-fund --no-audit --silent && npx tauri build --bundles app --features whisper)

BUNDLE="target/release/bundle/macos"
APP="$BUNDLE/Colibrí.app"
codesign --verify --deep --strict "$APP"

echo "==> DMG"
STAGE="$(mktemp -d)"
cp -R "$APP" "$STAGE/Colibrí.app"
ln -s /Applications "$STAGE/Applications"
sed "s/@VERSION@/$VERSION/" docs/instalar.txt > "$STAGE/Cómo instalar Colibrí.txt"
mkdir -p dist
rm -f dist/Colibri-mac-apple-silicon.dmg
hdiutil create -volname "Colibrí" -srcfolder "$STAGE" -ov -format UDZO -quiet dist/Colibri-mac-apple-silicon.dmg
hdiutil verify -quiet dist/Colibri-mac-apple-silicon.dmg
rm -rf "$STAGE"

echo "==> Paquete de actualización"
cp "$BUNDLE/Colibrí.app.tar.gz" dist/Colibri.app.tar.gz
python3 - "$VERSION" "$NOTES" "$BUNDLE/Colibrí.app.tar.gz.sig" <<'PY'
import datetime, json, sys
version, notes, sig = sys.argv[1], sys.argv[2], open(sys.argv[3]).read().strip()
json.dump({
    "version": version,
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": {
        "darwin-aarch64": {
            "signature": sig,
            "url": f"https://github.com/achilan/colibri/releases/download/v{version}/Colibri.app.tar.gz",
        }
    },
}, open("dist/latest.json", "w"), indent=2, ensure_ascii=False)
PY

echo "==> Subiendo los cambios"
git add -A
git diff --cached --quiet || git commit -q -m "Colibrí $VERSION" -m "$NOTES" ${COLIBRI_COMMIT_TRAILER:+-m "$COLIBRI_COMMIT_TRAILER"}
git push -q origin main

echo "==> Publicando en GitHub"
SHA="$(shasum -a 256 dist/Colibri-mac-apple-silicon.dmg | cut -c1-64)"
gh release create "v$VERSION" \
  dist/Colibri-mac-apple-silicon.dmg dist/Colibri.app.tar.gz dist/latest.json \
  --repo "$REPO" --title "Colibrí $VERSION" \
  --notes "$NOTES

**[Descargar para Mac](https://github.com/$REPO/releases/latest/download/Colibri-mac-apple-silicon.dmg)** (Apple Silicon, macOS 12 o posterior). Quien ya tenga Colibrí 0.2.2 o posterior recibe esta versión desde la propia app.

SHA-256 del DMG: \`$SHA\`"

echo "Listo: https://github.com/$REPO/releases/tag/v$VERSION"
