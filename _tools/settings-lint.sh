#!/usr/bin/env bash
# Settings guardrails (_docs/inbox/completed/settings-ux.md §8): fail on a hit under crates/kubiq/src/ui/.
# Run by `just settings-lint`, which `just verify` includes.
# A line that must keep a flagged shape carries `// settings-lint: allow`.
set -u
set -o pipefail
command -v rg >/dev/null || { echo "settings-lint: rg (ripgrep) is required"; exit 2; }
cd "$(dirname "$0")/.."
ui=crates/kubiq/src/ui
allow='settings-lint: allow'
# The files that draw settings pages: every file that uses the settings shell, minus the kit and the
# sink specimens, plus the Studio crate when it sits beside this one.
mapfile -t files < <(rg -l 'section_page|form_page|detail_page|record_list' $ui \
  | rg -v "^$ui/(kit/|sink/style\.rs)" | sort)
studio=../kubiq-studio/crates/kubiq-studio/src
[ -d "$studio" ] && mapfile -t -O "${#files[@]}" files < <(find "$studio" -name '*.rs' | sort)
fail=0
# Drop `file:line:text` hits whose line, or the line before or after it, carries the allow comment.
# rustfmt moves a trailing comment onto its own line, so the neighbours count too.
drop_allowed() {
  local file line rest
  while IFS=: read -r file line rest; do
    [ -n "$file" ] || continue
    sed -n "$((line > 1 ? line - 1 : 1)),$((line + 1))p" "$file" | grep -q "$allow" \
      || echo "$file:$line:$rest"
  done
}
# check <message> <pattern> <file>...  (comment lines and allowed lines are skipped)
check() {
  local msg=$1 pat=$2
  shift 2
  local hits
  hits=$(rg -n --no-heading -e "$pat" "$@" 2>/dev/null | rg -v -e '^[^:]+:[0-9]+:\s*//' \
    | drop_allowed || true)
  if [ -n "$hits" ]; then
    echo "settings-lint: $msg"
    echo "$hits" | sed 's/^/  /'
    fail=1
  fi
}

# A dimmed look says nothing. Scanned over every file under ui/ that draws a settings page, and over
# the kb, store and api folders, which hold settings forms too.
check "dimmed button: use a disabled button that says why" \
  '\.opacity\(0\.[1-6]' "${files[@]}" $ui/kb $ui/store $ui/api
check "px(52.) is the old fixed width" 'px\(52\.\)' "${files[@]}"
# A literal false focus, also when the call spans lines.
hits=$(rg -U -n --no-heading '\bfield\([^;]*?,\s*false,?\s*\)' "${files[@]}" 2>/dev/null \
  | rg -v -e '^[^:]+:[0-9]+:\s*//' | drop_allowed || true)
if [ -n "$hits" ]; then
  echo "settings-lint: field() with a literal false focus: pass the real focus"
  echo "$hits" | sed 's/^/  /'
  fail=1
fi
# The host manager and the board import draw modals opened from the window, outside the settings
# dialog. Those lines carry the allow comment.
check "modal in a settings file: drill in or confirm in place" \
  '\b(confirm_modal|modal\w*)\(' "${files[@]}"
# One tag style and one verb style across sections (settings-ux §8, D11).
check "badge in a settings row: a type is type_tag, a state is state_chip" \
  '\bbadge\(' "${files[@]}"
check "an Add carries no ellipsis: \"Add <noun>\"" '"Add [^"]*(\\u\{2026\}|…)"' "${files[@]}"
check "Test and Clone on a row are row_verb, a labelled quick verb" \
  'RowAction::(Test|StopTest|Clone)\b' "${files[@]}"
check "ids in a user-facing string: no (A7), Gnn or Dnn" \
  '"[^"]*(\([A-Z][0-9]+\)|\b[GD][0-9]{2,3}\b)[^"]*"' "${files[@]}"

# A pointer names a nav label, as written in the nav.
labels=$(rg -U -o --no-filename 'section\(\s*(crate::ext::)?ids::\w+,\s*"[^"]+"' $ui \
  | grep -o '"[^"]*"$' | tr -d '"'
  rg -U -o --no-filename 'SettingsSectionSpec \{[^}]*?label:\s*"[^"]+"' $ui \
  | grep -o '"[^"]*"$' | tr -d '"')
bad=$(rg -n --no-heading -o 'Settings (›|→) [A-Za-z][A-Za-z ]*' "${files[@]}" $ui/onboarding 2>/dev/null \
  | while IFS= read -r line; do
      rest=$(echo "$line" | sed -E 's/.*Settings (›|→) //')
      ok=0
      while IFS= read -r label; do
        case "$rest" in "$label" | "$label "*) ok=1 ;; esac
      done <<<"$labels"
      [ $ok = 1 ] || echo "$line"
    done)
if [ -n "$bad" ]; then
  echo "settings-lint: 'Settings › <label>' where the label is not a nav label"
  echo "$bad" | sed 's/^/  /'
  fail=1
fi

check "framed_active belongs to ui/sink/ only" 'framed_active' \
  $(find $ui -name '*.rs' -not -path "$ui/sink/*")

exit $fail
