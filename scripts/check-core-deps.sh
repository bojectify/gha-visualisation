#!/usr/bin/env bash
# Fails if gha-core (directly or transitively) depends on a UI crate.
# gha-core is shared with the mobile apps, so it must stay UI-free.
# See ARCHITECTURE.md → "UI toolkit: gpui-kit" (rule 4).
set -euo pipefail

cd "$(dirname "$0")/.."

forbidden='^(gpui|gpui-pre|gpui-kit|gpui-component|gpui-base|gpui-fast|gpui_platform|gpui-pre-[a-z-]+)$'

deps=$(cargo tree -p gha-core --edges normal,build --prefix none --format '{p}' \
  | awk '{print $1}' | sort -u)

if offenders=$(grep -E "$forbidden" <<<"$deps"); then
  echo "error: gha-core must not depend on UI crates, found:" >&2
  echo "$offenders" | sed 's/^/  - /' >&2
  exit 1
fi

echo "ok: gha-core has no UI dependencies"
