# dualbooth

Windows でペアリング済みの Bluetooth デバイスの鍵をレジストリから読み取り、Linux（BlueZ）の `/var/lib/bluetooth` に設定を作る TUI アプリケーション。Rust + ratatui。

<!--
Claude がリポジトリを読んでも分からないことだけを書く。構成やファイル配置の説明は不要。
このファイルはメインのセッションにも、すべてのサブエージェントにも読み込まれるので、
特定の役割に向けた指示は書かない（役割ごとの指示は .claude/agents/ と .claude/skills/ に置く）。
-->

## 検証

- 一括検証: `.claude/hooks/check.sh`（fmt・clippy・テスト。`Cargo.toml` ができるまでは終了コード 3 を返す）
- 単一のテストの実行: `cargo test -p <crate> <テスト名の一部>`
- アプリの起動: `cargo run -p dualbooth-tui`
- 画面確認: tmux の中で起動し、キー入力を送って画面を取得する。tmux が PATH になければ、各コマンドを `nix shell nixpkgs#tmux -c` 経由で実行する。

  ```sh
  tmux -L dualbooth new-session -d -x 80 -y 24 'cargo run -p dualbooth-tui'
  tmux -L dualbooth send-keys Down Enter
  tmux -L dualbooth capture-pane -p -e > screen.ansi   # -e で色と装飾も残る
  tmux -L dualbooth kill-server
  ```

## UI の前提（UI を変えるタスクだけが参照する。起動と画面確認の手順は「検証」節）

- 確認する端末サイズ: 80×24（最小）と 120×40
- 配色モード: 暗い背景、明るい背景、`NO_COLOR`
- 表示言語: 日本語と英語（ロケールで切り替える）。どちらでも崩れないことを確かめる
- 操作の種類（主・副・危険）とスタイル、色の定義場所: `crates/dualbooth-tui/src/theme.rs`
- 利用者が画面で下す主な判断: 接続情報の入手方法を選ぶ / アダプターとデバイスを選ぶ / 書き込む内容を確かめる / 結果を確かめる

## 規約（コードからは読み取れないもの）

- ロジックは `crates/dualbooth-core`、TUI は `crates/dualbooth-tui` に置く。後で Qt などの GUI を足すため、core は ratatui や crossterm に依存させず、端末への入出力もさせない。進捗、確認、エラーは型で返し、表示方法はフロントエンドが決める。
- UI は一般ユーザー権限で動かす。root 権限が必要な処理だけを補助コマンドに切り出し、pkexec / run0 / sudo / doas のうち使えるもので実行する。補助コマンドは入力を信用せず、書き込み先を自分で検証する。
- 画面の文言は日英とも 1 か所で定義する。値とラベルを組み合わせた文字列も共通関数で作り、部品の中で組み立てない。
- 新しい依存を入れる前に、標準ライブラリや既存の依存で代替できないか確かめる。

## 注意点

- リンクキー、LTK、IRK は秘密情報。ログ、エラーメッセージ、画面、作業記録に値を出さない。実機のハイブや `/var/lib/bluetooth` の内容をリポジトリに入れず、テストデータは架空の値で作る。
- Windows 側には書き込まない。ハイブは読み取り専用で扱う（`reged -x` は対話なしで `.reg` 形式に書き出せる。`reged` は chntpw に同梱）。
- 開発、テスト、レビューで、実機の `/var/lib/bluetooth` への書き込みや bluetooth サービスの再起動をしない。書き込み先を差し替えられるようにし、一時ディレクトリで確かめる。実機での確認は人間が行う。
- `BTHPORT\Parameters\Keys\<アダプター>` の値は、名前がすべてデバイスのアドレスとは限らない（`CentralIRK` などが混ざる）。BLE デバイスは値ではなくサブキーになる。

## 作業の進め方

- 機能追加や修正は `/dev-flow <依頼内容>` で進める（要件確認 → 設計 → 設計レビュー → 実装 → コード/UX レビュー → QA）。
- 作業の記録は `.dev-flow/<タスクID>/` に置く。
- リモートへの push、PR の作成やマージ、本番環境に影響する操作は、人間に指示されたときだけ行う。
