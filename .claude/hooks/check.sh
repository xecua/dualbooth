#!/bin/sh
# dev-flow の一括検証スクリプト。
#
# 終了コード
#   0: すべて通った
#   2: どれかが失敗した（Stop フックで差し戻すために 2 を使う）
#   3: 検証を実行できない（Cargo.toml がまだない。オーケストレータが受付時に人間へ伝える）
#
# 検証を足すときは、下の「検証コマンド」の節に書く。
# パイプや && を含むコマンドは `run sh -c '...'` の形で書く。
# 失敗時は、出力の末尾 CHECK_TAIL_LINES 行（既定 100）だけを表示する。

set -u
cd "${CLAUDE_PROJECT_DIR:-$(dirname "$0")/../..}" || exit 2

TAIL_LINES=${CHECK_TAIL_LINES:-100}
configured=0

run() {
  configured=1
  log=$(mktemp) || exit 2
  printf '+ %s\n' "$*" >&2
  if "$@" >"$log" 2>&1; then
    rm -f "$log"
  else
    status=$?
    printf 'FAILED (exit %s): %s\n--- 出力の末尾 %s 行 ---\n' "$status" "$*" "$TAIL_LINES" >&2
    tail -n "$TAIL_LINES" "$log" >&2
    rm -f "$log"
    exit 2
  fi
}

# ---- 検証コマンド ----------------------------------------------
if [ -f Cargo.toml ]; then
  run cargo fmt --all --check
  run cargo clippy --workspace --all-targets -- -D warnings
  run cargo test --workspace
fi
# ----------------------------------------------------------------

if [ "$configured" -eq 0 ]; then
  echo "check.sh: Cargo.toml がまだないため、検証を実行していません（作成後は自動で有効になります）" >&2
  exit 3
fi

echo "check.sh: すべての検証が通りました" >&2
exit 0
