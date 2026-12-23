#!/bin/sh
# PreToolUse（Edit / Write / NotebookEdit）用フック。
# 設計・レビュー担当のエージェントが、.dev-flow/ の外へ書き込むのを止める。
# jq が必要。見つからない場合は、安全側に倒して書き込みを止める。

if ! command -v jq >/dev/null 2>&1; then
  echo "restrict-writes: jq が見つからないため書き込みを止めました。jq を導入してください。" >&2
  exit 2
fi

path=$(jq -r '.tool_input.file_path // .tool_input.notebook_path // empty')
root=${CLAUDE_PROJECT_DIR:-$(pwd)}

case "$path" in
  *'/../'* | *'/..' | '../'* | '..')
    echo "restrict-writes: '..' を含むパスには書き込めません: $path" >&2
    exit 2
    ;;
  "$root"/.dev-flow/* | .dev-flow/*)
    exit 0
    ;;
esac

echo "restrict-writes: このエージェントが書き込めるのは .dev-flow/ の中だけです: $path" >&2
exit 2
