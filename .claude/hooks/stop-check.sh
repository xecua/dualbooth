#!/bin/sh
# implementer の Stop フック（サブエージェントの中では SubagentStop として動く）。
#
# 検証に失敗していれば、終了を一度だけ差し戻す。差し戻し後の二度目の終了は止めない。
# 設計上の問題で BLOCKED を返したい場合に、実装担当を閉じ込めないため。
# 最終的な合否は、オーケストレータの検証ゲートが判定する。

input=$(cat)

if printf '%s' "$input" | grep -Eq '"stop_hook_active"[[:space:]]*:[[:space:]]*true'; then
  exit 0
fi

"${CLAUDE_PROJECT_DIR:-.}/.claude/hooks/check.sh"
status=$?

# 2 = 検証失敗 → 差し戻す。3（未設定）やその他は差し戻さない。
if [ "$status" -eq 2 ]; then
  exit 2
fi
exit 0
