#!/usr/bin/env bash
# Download the source assets of the character spike into spikes/character/assets-src/
# (git-ignored). Every file is pinned in assets.lock by SHA-256 and size; a file
# that does not match is deleted and the script fails.
#
#   spikes/character/tools/fetch-assets.sh            # download + verify + unpack
#   spikes/character/tools/fetch-assets.sh --verify   # only check what is on disk
#
# Needs: bash, curl, unzip, python3, shasum or sha256sum. No account, no cookies
# kept: everything is an anonymous download from the author's own distribution
# (see ../ASSETS.md for authors and licenses).
#
# assets.lock columns (tab-separated): sha256, bytes, destination, source.
#   source = https://...                      plain URL
#          = itch:<user>/<game>/<upload id>   free itch.io upload (signed URL is
#                                             requested per run, the id is the pin)
#          = kenney:<asset slug>              kenney.nl (signed link per run)
# A destination ending in .zip is unpacked next to itself (foo.zip -> foo/).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
LOCK="$HERE/assets.lock"
DEST="${WE_CHARACTER_ASSETS:-$HERE/../assets-src}"
UA="we-character-fetch/1.0"
VERIFY_ONLY=0
[ "${1:-}" = "--verify" ] && VERIFY_ONLY=1

if command -v sha256sum >/dev/null 2>&1; then
  sha() { sha256sum "$1" | cut -d' ' -f1; }
else
  sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
fi

json_url() { python3 -I -c 'import json,sys; print(json.load(sys.stdin)["url"])'; }

# Print the short-lived download URL of a free itch.io upload.
itch_url() { # <user> <game> <upload id>
  local page="https://$1.itch.io/$2" jar html csrf
  jar="$(mktemp)"; html="$(mktemp)"
  curl -fsS -A "$UA" -c "$jar" -o "$html" "$page" || { rm -f "$jar" "$html"; return 1; }
  csrf="$(sed -n 's/.*name="csrf_token" value="\([^"]*\)".*/\1/p' "$html" | head -n 1)"
  curl -fsS -A "$UA" -b "$jar" -X POST --data-urlencode "csrf_token=$csrf" "$page/file/$3" | json_url || { rm -f "$jar" "$html"; return 1; }
  rm -f "$jar" "$html"
}

# Print the short-lived download URL of a kenney.nl asset pack.
kenney_url() { # <asset slug>
  local id
  id="$(printf 'assets/%s' "$1" | od -An -tx1 | tr -d ' \n')"
  curl -fsS -A "$UA" -e "https://kenney.nl/assets/$1" "https://kenney.nl/download-link/$id" | json_url
}

resolve() { # <source> -> URL
  case "$1" in
    itch:*)   local s="${1#itch:}"; local user="${s%%/*}"; s="${s#*/}"; itch_url "$user" "${s%%/*}" "${s#*/}" ;;
    kenney:*) kenney_url "${1#kenney:}" ;;
    https://*) printf '%s\n' "$1" ;;
    *) echo "unknown source: $1" >&2; return 1 ;;
  esac
}

# itch.io answers scripts from some networks with a bot check (HTTP 403): a browser passes it.
by_hand() { # <source> <destination file>
  local page="$1" s
  case "$1" in
    itch:*)   s="${1#itch:}"; page="https://${s%%/*}.itch.io/"; s="${s#*/}"; page="$page${s%%/*} (the free Standard download)" ;;
    kenney:*) page="https://kenney.nl/assets/${1#kenney:}" ;;
  esac
  echo "  cannot download it from here. In a browser: $page"
  echo "  save the file as $2 and run this script again (it checks the SHA-256 and unpacks)"
}

mkdir -p "$DEST"
fail=0; fetched=0; kept=0
while IFS=$'\t' read -r want bytes rel src; do
  case "$want" in ''|'#'*) continue ;; esac
  case "$rel" in /*|*..*) echo "bad destination in lock: $rel" >&2; exit 1 ;; esac
  out="$DEST/$rel"
  if [ -f "$out" ] && [ "$(sha "$out")" = "$want" ]; then
    kept=$((kept + 1))
  elif [ "$VERIFY_ONLY" = 1 ]; then
    echo "MISSING or CHANGED: $rel" >&2; fail=1; continue
  else
    mkdir -p "$(dirname "$out")"
    echo "fetch $rel ($bytes bytes)"
    if ! url="$(resolve "$src")" || ! curl -fsSL --retry 3 -A "$UA" -o "$out.part" "$url"; then
      rm -f "$out.part"
      by_hand "$src" "$out" >&2
      fail=1; continue
    fi
    got="$(sha "$out.part")"
    if [ "$got" != "$want" ]; then
      rm -f "$out.part"
      echo "SHA-256 MISMATCH: $rel" >&2
      echo "  expected $want" >&2
      echo "  got      $got  (the author replaced the file: review it, then update assets.lock)" >&2
      fail=1; continue
    fi
    mv "$out.part" "$out"
    fetched=$((fetched + 1))
    case "$out" in *.zip) [ ! -d "${out%.zip}" ] || { chmod -R u+rwX "${out%.zip}"; rm -rf "${out%.zip}"; } ;; esac
  fi
  case "$out" in
    *.zip)
      if [ ! -d "${out%.zip}" ]; then
        mkdir -p "${out%.zip}.tmp"
        unzip -q -o "$out" -d "${out%.zip}.tmp"
        chmod -R u+rwX "${out%.zip}.tmp"   # some archives carry read-only directories
        mv "${out%.zip}.tmp" "${out%.zip}"
      fi ;;
  esac
done < "$LOCK"

echo "assets: $fetched fetched, $kept already present, in $(cd "$DEST" && pwd -P | sed 's|.*/spikes/|spikes/|')"
[ "$fail" = 0 ] || { echo "some assets are missing or failed verification" >&2; exit 1; }
