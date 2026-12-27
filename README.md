# dualbooth

Windows と Linux のデュアルブート環境で、同じ Bluetooth デバイスをペアリングし直さずに両方の OS で使えるようにする TUI アプリケーションです。Windows に保存された接続用の鍵を読み取り、選んだデバイスだけを Linux（BlueZ）の設定に書き込みます。

- Classic と BLE に対応しています。BLE は実験的な対応です。
- Windows 側には何も書き込みません。
- 書き込んだデバイスへの最初の接続も、アプリが行います。デバイスの電源を入れて、画面の案内に従ってください。
- 既にあるペアリングを置き換えるときは、元の設定をバックアップし、元に戻すコマンドを表示します。

## 必要なもの

- BlueZ を使っている Linux（BlueZ 5.87 の形式に合わせています）
- `pkexec`、`run0`、`sudo`、`doas` のどれか
- 自動で再起動し、つなぎ直すには systemd（`systemctl` と `busctl`）。ない環境では、書き込みの後に手動で bluetooth サービスを再起動します。`busctl` もなければ、最初の接続はデスクトップの Bluetooth 設定から行います。

## ビルドと起動

```sh
cargo build --workspace
target/debug/dualbooth-tui
```

接続情報の入手方法（C ドライブ、SYSTEM ハイブのファイル、.reg ファイル）を選ぶと、手順を画面で確かめられます（`?` キー）。

選ぶのは、今 Windows で使えているデバイスだけにしてください。後から Linux でペアリングし直したデバイスを置き換えると、使えなくなるおそれがあります。

Windows では、スマートフォンが「接続済み」と表示されないことがあります。表示だけでは、ペアリングが無効になったとは限りません。Windows からスマートフォンへファイルを送るなどして、実際に使えるかを確かめてください。使えれば、ペアリングし直す必要はありません。

アプリ本体は一般ユーザーの権限で動きます。最初の接続にも、管理者の権限は使いません。`/var/lib/bluetooth` への書き込みとサービスの再起動だけを、補助コマンド `dualbooth-helper` が管理者の権限で行います。補助コマンドは `/usr/libexec/dualbooth/dualbooth-helper` にあればそれを使い、なければ `dualbooth-tui` と同じディレクトリのものを使います。

バックアップは `/var/lib/dualbooth/backups/<日時>/` に作ります。鍵を含むので、不要になったら消してください。

## 構成

| クレート | 役割 |
| --- | --- |
| `dualbooth-core` | レジストリの読み取り、変換、BlueZ への問い合わせ。端末には触れない |
| `dualbooth-tui` | 画面 |
| `dualbooth-helper` | 管理者の権限で動く補助コマンド |
| `dualbooth-testkit` | 架空の鍵でテストデータを作る |

## 実機に触れずに試す

`DUALBOOTH_SANDBOX` にディレクトリを指定すると、書き込み先と外部コマンドがすべてその中のものに替わります。権限の昇格も、BlueZ への問い合わせもしません。画面の右上に `[SANDBOX]` と表示されます。

```sh
cargo build --workspace
cargo run -p dualbooth-testkit -- /tmp/dualbooth-sandbox   # 架空のデータを作る
DUALBOOTH_SANDBOX=/tmp/dualbooth-sandbox target/debug/dualbooth-tui
```

読み込みの対象には、`/tmp/dualbooth-sandbox/input/` の中のファイルを指定します。C ドライブの候補は `<dir>/mountinfo` から作るので、実機のドライブは出ません。このファイルの行を足したり消したりすると、マウントの変化を試せます。

`<dir>` の中の `systemctl`、`systemd-run`、`busctl`、`elevate` は、置き換えられるシェルスクリプトです。たとえば `systemctl` が 0 以外で終わるようにすると、再起動の失敗を試せます。

## テスト

```sh
cargo test --workspace
```

一般ユーザーで実行してください。root では、補助コマンドが sandbox での実行を拒否するため失敗します。

端末を閉じたときのテストは、util-linux の `script` と `setsid` で擬似端末を作ります。
