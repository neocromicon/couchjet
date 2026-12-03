#!/bin/sh
# Required only on trusted builds. Never generates or rotates a key.
set -eu
KEYFILE="$RUNNER_TEMP/couchjet-release.jks"
case "$1" in
 prepare)
  : "${ANDROID_KEYSTORE_BASE64:?Missing permanent signing secret}"
  : "${COUCHJET_KEYSTORE_PASSWORD:?Missing permanent signing password}"
  : "${COUCHJET_KEY_ALIAS:?Missing permanent signing alias}"
  : "${COUCHJET_KEY_PASSWORD:?Missing permanent key password}"
  umask 077
  printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 --decode > "$KEYFILE"
  EXPECTED=$(tr -d '[:space:]' < apps/android/release-cert.sha256)
  ACTUAL=$(keytool -exportcert -keystore "$KEYFILE" -alias "$COUCHJET_KEY_ALIAS" \
    -storepass:env COUCHJET_KEYSTORE_PASSWORD | shasum -a 256 | cut -d' ' -f1)
  test "$ACTUAL" = "$EXPECTED" || { echo 'Permanent keystore does not match pinned certificate'; exit 1; }
  printf 'COUCHJET_KEYSTORE=%s\n' "$KEYFILE" >> "$GITHUB_ENV"
  ;;
 verify)
  APK="$2"
  TOOL_DIR=$(find "$ANDROID_HOME/build-tools" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -1)
  EXPECTED=$(tr -d '[:space:]' < apps/android/release-cert.sha256)
  "$TOOL_DIR/apksigner" verify --print-certs "$APK" > "$RUNNER_TEMP/apk-certificate.txt"
  ACTUAL=$(sed -n 's/^.*Signer.* certificate SHA-256 digest: //p' "$RUNNER_TEMP/apk-certificate.txt" | head -1)
  test "$ACTUAL" = "$EXPECTED" || { echo 'APK signer certificate mismatch'; exit 1; }
  "$TOOL_DIR/aapt" dump badging "$APK" | head -1 > "$RUNNER_TEMP/apk-identity.txt"
  grep -q "name='dev.couchjet.android'" "$RUNNER_TEMP/apk-identity.txt"
  grep -q "versionCode='$ANDROID_VERSION_CODE'" "$RUNNER_TEMP/apk-identity.txt"
  echo "Verified APK identity, versionCode=$ANDROID_VERSION_CODE, certificate=$ACTUAL"
  ;;
 cleanup)
  if [ -f "$KEYFILE" ]; then
    if command -v shred >/dev/null 2>&1; then shred -u "$KEYFILE"; else rm -f "$KEYFILE"; fi
  fi
  ;;
 *) exit 2;;
esac
