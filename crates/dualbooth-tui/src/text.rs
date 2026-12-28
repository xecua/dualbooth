//! 画面の文言。日本語と英語をここだけで定義する。
//!
//! `{}` を含む文言は、`format::fill` で値を入れてから使う。

use crate::app::Method;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    Ja,
    En,
}

impl Lang {
    /// `LC_ALL`、`LC_MESSAGES`、`LANG` の順に見て、最初に空でないもので決める。
    pub fn from_locale(values: [Option<String>; 3]) -> Self {
        let locale = values.into_iter().flatten().find(|v| !v.is_empty());
        if locale.is_some_and(|l| l.starts_with("ja")) {
            Self::Ja
        } else {
            Self::En
        }
    }
}

macro_rules! texts {
    ($($id:ident: $ja:literal, $en:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum TextId { $($id),* }

        impl TextId {
            pub const ALL: &'static [TextId] = &[$(TextId::$id),*];
        }

        pub fn text(lang: Lang, id: TextId) -> &'static str {
            match (id, lang) {
                $((TextId::$id, Lang::Ja) => $ja,
                  (TextId::$id, Lang::En) => $en,)*
            }
        }
    };
}

texts! {
    // 見出し
    TitleSource: "接続情報の入手方法", "Where to read the pairing keys from";
    TitleGuide: "取得手順", "How to get the keys";
    TitleLocation: "場所の指定", "Choose the location";
    TitleLoading: "読み込み中", "Reading";
    TitleStale: "最新の内容でない可能性があります", "The keys may be out of date";
    TitleConfirm: "書き込む内容の確認", "Check what will be written";
    TitleWriting: "書き込みと接続", "Write and connect";
    TitleResult: "結果", "Result";
    TitleError: "続けられませんでした", "Could not continue";
    PaneSource: "読み込み元", "Source";
    PaneDevices: "デバイス", "Devices";
    PaneDetail: "詳細", "Details";
    TooSmall: "画面を広げてください（80x24 以上）", "Please enlarge the terminal (at least 80x24)";

    // ボタン
    Back: "閉じる", "Close";
    Continue: "このまま続ける", "Continue anyway";
    WriteAndRestart: "書き込んで再起動", "Write and restart";
    WriteOnly: "書き込みだけ行う", "Write only";
    RestartNow: "サービスを再起動", "Restart service";
    Retry: "やり直す", "Try again";
    WriteAgain: "書き込み直す", "Write again";
    ChooseElevator: "別の認証方法にする", "Authenticate another way";
    ConnectAgain: "もう一度接続する", "Connect again";
    StopConnecting: "接続をやめる", "Stop connecting";

    // キー案内
    KeyMove: "移動", "Move";
    KeyOpen: "開く", "Open";
    KeySource: "読み込み元", "Source";
    KeyDetail: "詳細", "Details";
    KeyScroll: "本文", "Scroll";
    KeyEnter: "決定", "OK";
    KeyButtons: "ボタン", "Buttons";
    KeyBack: "閉じる", "Close";
    KeyGuide: "手順", "How-to";
    KeyQuit: "終了", "Quit";
    MoreBelow: "↓ 続きがあります", "↓ More below";
    MoreAbove: "↑ 前があります", "↑ More above";

    // 入手方法
    SourceLead: "Windows でペアリングしたデバイスの接続情報を、どの方法で読み込みますか。", "How would you like to read the pairing keys from Windows?";
    MethodDrive: "C ドライブを直接読む（おすすめ）", "Read the C drive directly (recommended)";
    MethodDriveHint: "Windows を完全にシャットダウンし、C ドライブを Linux でマウントして使います。", "Shut Windows down fully, then mount the C drive in Linux.";
    MethodHive: "SYSTEM ハイブのファイルを使う", "Use a SYSTEM hive file";
    MethodHiveHint: "Windows の標準のコマンドで書き出します。管理者の権限が必要です。", "Export it with a built-in Windows command. Needs administrator rights.";
    MethodReg: ".reg ファイルを使う", "Use a .reg file";
    MethodRegHint: "レジストリから書き出します。管理者の権限と PsExec が必要です。", "Export it from the registry. Needs administrator rights and PsExec.";
    SourceGuideHint: "? を押すと、選んでいる方法の取得手順を読めます。", "Press ? to see the steps for the highlighted method.";

    // 取得手順: C ドライブ
    GuideDrivePermission: "必要な権限: Windows の管理者の権限は不要です。Linux でのマウントには管理者の権限が必要なことがあります。", "Rights needed: none in Windows. Mounting the drive in Linux may need administrator rights.";
    GuideDriveShutdown: "Windows のコマンド プロンプトで次のコマンドを実行し、完全にシャットダウンします。", "In a Windows Command Prompt, run this command to shut down fully.";
    GuideDriveMount: "Linux を起動し、C ドライブを読み取り専用でマウントします。BitLocker を使っている場合は、解除してからマウントしてください。", "Start Linux and mount the C drive read-only. If it uses BitLocker, unlock it first.";
    GuideDriveSelect: "このアプリに戻り、マウントした場所を選びます。", "Back in this app, choose where it is mounted.";
    GuideDriveNote: "スタート メニューの「シャットダウン」では、高速スタートアップのために最新の内容が保存されないことがあります。", "\"Shut down\" in the Start menu may leave the latest changes unsaved because of Fast Startup.";

    // 取得手順: SYSTEM ハイブ
    GuideHivePermission: "必要な権限: Windows の管理者の権限が必要です。", "Rights needed: administrator rights in Windows.";
    GuideHiveOpen: "Windows でコマンド プロンプトを「管理者として実行」で開きます。", "In Windows, open Command Prompt with \"Run as administrator\".";
    GuideHiveSave: "次のコマンドを実行します。SYSTEM.hiv というファイルができます。", "Run this command. It creates a file named SYSTEM.hiv.";
    GuideHiveSelect: "このアプリに戻り、できたファイルの場所を入力します。C ドライブをマウントしていれば、その中の次の場所にあります。USB メモリーなどに写したファイルも使えます。", "Back in this app, enter the location of the file. On a mounted C drive it is at the path below. A copy on a USB drive also works.";

    // 取得手順: .reg
    GuideRegPermission: "必要な権限: Windows の管理者の権限と、Microsoft の PsExec が必要です。鍵は SYSTEM アカウントでしか読めないためです。PsExec を入れたくなければ、「SYSTEM ハイブのファイルを使う」方法を選んでください。", "Rights needed: administrator rights in Windows, plus PsExec from Microsoft, because only the SYSTEM account can read the keys. If you would rather not install PsExec, use a SYSTEM hive file instead.";
    GuideRegPsexec: "コマンド プロンプトを「管理者として実行」で開き、次のコマンドを実行します。SYSTEM アカウントのコマンド プロンプトが開きます。", "Open Command Prompt with \"Run as administrator\" and run this command. A Command Prompt for the SYSTEM account opens.";
    GuideRegCd: "開いたウィンドウで、次のコマンドを実行します。", "In the new window, run this command.";
    GuideRegExport: "続けて、次のコマンドを実行します。bt.reg というファイルができます。", "Then run this command. It creates a file named bt.reg.";
    GuideRegSelect: "このアプリに戻り、できたファイルの場所を入力します。C ドライブをマウントしていれば、その中の次の場所にあります。USB メモリーなどに写したファイルも使えます。", "Back in this app, enter the location of the file. On a mounted C drive it is at the path below. A copy on a USB drive also works.";
    GuidePsexecPage: "PsExec の入手先:", "Get PsExec from:";
    GuideDeleteFile: "できたファイルには接続用の鍵が含まれます。使い終わったら消してください。", "The file contains the keys for your devices. Delete it when you are done.";
    GuideUserName: "<ユーザー名>", "<user name>";

    // 場所の指定
    LocationDrive: "C ドライブをマウントした場所を選んでください。", "Choose where the C drive is mounted.";
    LocationDriveNone: "マウント済みの Windows のドライブは見つかりませんでした。マウントした場所を入力するか、マウントしてから、閉じて開き直してください。", "No mounted Windows drive was found. Enter where it is mounted. Or mount it now, then close and reopen this dialog.";
    LocationDriveSearching: "Windows のドライブを探しています。マウントした場所を入力することもできます。", "Looking for Windows drives. You can also enter where the drive is mounted.";
    LocationHive: "SYSTEM ハイブのファイルの場所を入力してください。", "Enter the location of the SYSTEM hive file.";
    LocationReg: ".reg ファイルの場所を入力してください。", "Enter the location of the .reg file.";
    LocationInput: "場所を入力", "Enter a location";
    LocationEmpty: "場所を入力してください。", "Enter a location first.";
    LoadingFrom: "読み込み元", "Reading from";
    LoadingCloseStops: "閉じると、読み込みをやめます。", "Closing this stops reading.";
    SourceDrive: "C ドライブ", "C drive";
    SourceHive: "SYSTEM ハイブ", "SYSTEM hive";
    SourceReg: ".reg ファイル", ".reg file";
    SourceNone: "なし", "None";
    MayBeStale: "最新でない可能性", "may be out of date";

    // 鮮度
    StaleLead: "読み込んだ内容に、最近の変更が含まれていない可能性があります。", "Recent changes may be missing from what was read.";
    StaleLogsMissing: "Windows がまだ書き込み終えていない変更があり、それを補う記録も見つかりません。ハイブを写して使っている場合は、ハイブと .LOG1、.LOG2 の 3 つを、元の名前のまま同じ場所に写してください。", "Windows had not finished saving some changes, and the logs that would complete them were not found. If you are using a copy of the hive, copy all three files (the hive, .LOG1 and .LOG2) to the same folder with their original names.";
    StaleLogsIncomplete: "Windows がまだ書き込み終えていない変更の一部が、含まれていない可能性があります。ハイブを写して使っている場合は、ハイブと .LOG1、.LOG2 の 3 つを、元の名前のまま同じ場所に写してください。", "Some changes that Windows had not finished saving may be missing. If you are using a copy of the hive, copy all three files (the hive, .LOG1 and .LOG2) to the same folder with their original names.";
    StaleLogFormat: "Windows がまだ書き込み終えていない変更の記録が古い形式のため、反映できませんでした。", "The logs of unsaved changes are in an old format and could not be applied.";
    StaleHibernated: "Windows が休止状態か、高速スタートアップで終了しています。最近ペアリングしたデバイスが含まれないことがあります。", "Windows is hibernated or was shut down with Fast Startup. Recently paired devices may be missing.";
    StaleHibernationUnknown: "Windows が休止状態かどうかを確かめられませんでした。", "Could not check whether Windows is hibernated.";
    FullShutdown: "最新の内容にするには、Windows を起動し、コマンド プロンプトで次のコマンドを実行して、完全にシャットダウンしてください。", "To get the latest keys, start Windows and run this command in Command Prompt to shut down fully.";
    StaleChoice: "目的のデバイスを以前からペアリングしている場合は、このまま続けられることがあります。", "If you paired the device a while ago, continuing may be fine.";

    // 種別と状態
    KindClassic: "Classic", "Classic";
    KindLe: "BLE（実験的）", "BLE (experimental)";
    KindDual: "Classic + BLE（実験的）", "Classic+BLE (experimental)";
    StatusNotPaired: "未登録", "Not paired";
    StatusPaired: "登録済み", "Paired";
    StatusUnknown: "不明", "Unknown";
    AdapterMissing: "この PC の Linux では見つかりません", "Not found in Linux on this PC";
    NoName: "名前なし", "No name";

    // デバイス一覧
    ColumnName: "名前", "Name";
    ColumnAddress: "アドレス", "Address";
    ColumnKind: "種別", "Type";
    ColumnStatus: "Linux 側", "In Linux";
    ColumnState: "状態", "State";
    Adapter: "アダプター", "Adapter";
    LinuxName: "Linux での名前", "Name in Linux";
    CannotWrite: "書き込めません", "Cannot be written";
    CannotWriteDetail: "このデバイスは書き込めません。理由は右の詳細にあります。", "This device cannot be written. See the details on the right.";
    DetailEmpty: "デバイスを選ぶと、ここに内容が出ます。", "Choose a device to see its details here.";
    ListNotLoaded: "まだ読み込んでいません。o を押して、読み込み元を選んでください。", "Nothing has been read yet. Press o to choose a source.";
    ListNotInSource: "今の読み込み元にないデバイス", "Not in the current source";
    ResultHere: "このアプリでの結果", "Result in this app";
    NotWrittenYet: "まだ書き込んでいません。", "Not written yet.";
    WritingNow: "書き込んでいます", "Writing";
    RowWriting: "書込中", "Writing";
    RowConnecting: "接続中", "Connecting";
    RowWaiting: "接続待ち", "Waiting";
    RowFinishing: "後処理中", "Finishing";
    RowNeedsRestart: "! 要再起動", "! Restart";
    RowUnknown: "! 結果不明", "! Unknown";
    RowNotWritten: "! 書込失敗", "! Not written";
    RowUnconnected: "! 未接続", "! Unconnected";
    RowDone: "完了", "Done";
    RowUnwritable: "書込不可", "Unwritable";
    RowExperimental: "実験的", "Experimental";
    ArrowToInput: "入力欄へは ↓ で移ります。入力欄では、文字のキーがそのまま入力されます。", "Press ↓ to go to the input field. There, letter keys type text.";
    QuitPending: "まだ終わっていない操作があります（最初の接続、または bluetooth サービスの再起動）。自分で済ませたなら、もう一度 q を押すと終了します。", "Something is not finished (a first connection or a restart of the bluetooth service). If you have done it yourself, press q again to quit.";
    SideClassic: "Classic 側", "Classic side";
    SideLe: "BLE 側", "BLE side";
    OnlyClassic: "Classic 側だけを書き込みます。", "Only the Classic side will be written.";
    OnlyLe: "BLE 側だけを書き込みます。", "Only the BLE side will be written.";
    ReasonKeyLength: "鍵の長さが正しくありません", "a key has the wrong length";
    ReasonMissing: "必要な値がそろっていません", "a required value is missing";
    ReasonAddressType: "アドレスの種類が分かりません", "the address type is unknown";
    ReasonNotIdentity: "一時的なアドレスで登録されているため、Linux では使えません", "it is paired with a temporary address that Linux cannot use";
    ReasonEncSize: "鍵の強度の値が正しくありません", "the key strength value is invalid";

    // 確認
    ChooseWorkingInWindows: "今 Windows で使えているデバイスだけを書き込んでください。", "Do this only for a device that works in Windows now.";
    RepairedInLinux: "後から Linux でペアリングし直したものは、使えなくなるおそれがあります。", "A device that you later paired again in Linux may stop working.";
    ConfirmCreate: "新しく登録します。", "This adds a new pairing.";
    ConfirmReplace: "既存の登録を置き換えます。Linux 側で付けた名前や、信頼・ブロックなどの設定は失われます。対応サービスの一覧だけを引き継ぎ、元の設定はバックアップします。", "This replaces the existing pairing. The name, trust, block and other settings made in Linux are lost. Only the list of supported services is kept, and the old settings are backed up.";
    ConfirmReplaceIfExists: "登録があるか分かりません。あれば置き換え、Linux 側で付けた名前や、信頼・ブロックなどの設定は失われます。対応サービスの一覧だけを引き継ぎ、元の設定はバックアップします。", "This may already be paired. If so, the pairing is replaced: the name, trust, block and other Linux settings are lost. Only the list of supported services is kept, and the old settings are backed up.";
    ConfirmAborts: "「{}」の接続を試しています。書き込みを始めると中止します（後でもう一度試せます）。", "Still connecting to \"{}\". Writing stops that attempt (you can try it again later).";
    ConfirmAbortsQueue: "順番待ちのデバイスには、次の再起動の後に接続します。", "Devices waiting in line will be connected after the next restart.";
    ConfirmWaits: "「{}」の処理が続いています。終わると、ここから書き込めるようになります。", "\"{}\" is still being processed. You can write from here when it finishes.";
    NeedsAuth: "管理者の認証が必要です。", "Needs administrator authentication.";
    WillTrust: "信頼済みで登録し、接続時に許可を求めません。", "Set as trusted, so it connects without asking.";
    WillDisconnectAll: "bluetooth サービスを再起動すると、すべての Bluetooth デバイスが一度切断されます。", "The bluetooth service restart temporarily disconnects all devices.";
    KeyboardNamed: "{}を使用中です。", "You are using {}.";
    KeyboardUnnamed: "Bluetooth キーボードを使用中です。", "You are using a Bluetooth keyboard.";
    KeyboardInUse: "つながり直すまで（長いと約 5 分）入力できません。戻らなければ、キーを押すか電源を入れ直してください。", "You cannot type on it until it reconnects (up to about 5 minutes). If it does not come back, press a key or turn it off and on.";
    KeyboardIsTarget: "使用中のこのキーボードは、つながり直すまで（長いと約 5 分）入力できません。設定が合わないと再接続できないので、先に USB か本体のキーボードを使えるようにしてください。", "You cannot type on this keyboard until it reconnects (up to about 5 minutes). If the settings do not match, it cannot reconnect, so have a USB or built-in keyboard ready first.";
    AdapterMissingEffect: "このアダプターをつなぐまで、書き込んだ設定は使われません。", "The settings are not used until this adapter is plugged in.";
    UntrustedHelperNote: "次のファイルを root で実行します。管理者以外も書き換えられるので、心当たりがなければ中止してください。", "The file below runs as root, but users other than the administrator can change it. Stop if you do not recognize it.";
    NoSystemd: "この環境では、bluetooth サービスを自動で再起動できません。書き込んだ後、手動で再起動してください。", "The bluetooth service cannot be restarted automatically on this system. Restart it yourself after writing.";

    // 書き込み中
    AuthWaiting: "認証を待っています。", "Waiting for authentication.";
    AuthPrompt: "書き込みには管理者の権限が必要です。{} で認証します。", "Writing needs administrator rights. Authenticate with {}.";
    WritingNoInput: "書き込みが終わるまで、閉じられません。", "This cannot be closed until writing finishes.";
    StepAuth: "管理者の認証", "Authenticate";
    StageStop: "bluetooth サービスの停止", "Stop the bluetooth service";
    StageWrite: "書き込み", "Write";
    StageStart: "bluetooth サービスの起動", "Start the bluetooth service";
    StepConnect: "最初の接続", "First connection";
    StageDone: "完了", "Done";
    StageRunning: "実行中", "In progress";
    StageWaiting: "待機中", "Waiting";

    // 結果
    HeadingReconnected: "使用中だったデバイス", "Devices that were in use";
    ConnectionLabel: "接続", "Connection";
    ResultCreated: "新しく登録しました", "Pairing added";
    ResultReplaced: "置き換えました", "Pairing replaced";
    ResultAlreadyExists: "既に登録があるため、書き込んでいません", "Not written because the device is already paired in Linux";
    ResultFailed: "書き込めませんでした。今の設定は変わっていません", "Could not be written. The current settings are unchanged";
    ResultStillWritten: "前にこのアプリで書いた設定が残っています。", "The settings written earlier by this app are still in place.";
    ResultRetryExists: "既存の登録を置き換えるには、［やり直す］を選んで内容を確認してください。", "To replace the existing pairing, choose [Try again] and check the details.";
    WriteFromSource: "もう一度書き込むには、次の場所を読み込み直してください。", "To write this device again, read from this location again.";
    BackupAt: "元の設定のバックアップ:", "Backup of the old settings:";
    BackupOfWritten: "このアプリで新しく登録した設定のバックアップ:", "Backup of the settings this app first added:";
    RestoreWith: "元に戻すコマンド:", "Command to undo the change:";
    RestoreLater: "その後の書き込みの前に戻すコマンド:", "Commands to return to the state before each later write:";
    RestartManually: "手動で再起動するコマンド:", "Command to restart it yourself:";
    RestartIfNotDone: "まだ再起動していなければ、次のコマンドで再起動してください。", "If you have not restarted the service yet, use this command.";
    RestartManuallyOther: "OpenRC の例です。ほかの環境では、それぞれの方法で再起動してください。", "This is an example for OpenRC. On other systems, restart the service in the usual way for that system.";
    CheckService: "サービスの状態を確かめるコマンド:", "Command to check the service:";
    FirstConnect: "デバイスの電源を入れてください。アプリが接続します。", "Turn the device on. The app will connect to it.";
    ConnectingClose: "閉じても続きます。一覧で Enter を押すと、ここに戻れます。", "Closing this does not stop it. Press Enter in the list to return.";
    StopStopsQueue: "［接続をやめる］を選ぶと、順番待ちのデバイスにも接続しません。", "[Stop connecting] also skips the devices waiting in line.";
    NoFirstConnect: "前の登録の対応サービスを引き継いだので、アプリからの最初の接続は要りません。デバイスの電源を入れて使ってください。", "The supported services were kept, so the app does not need to make a first connection. Turn the device on to use it.";
    FirstConnectAfterRestart: "あと 1 つ操作が必要です。", "One more step is needed.";
    RestartToConnect: "［サービスを再起動］を選ぶと、アプリが最初の接続まで行います。", "Choose [Restart service]. The app will then make the first connection too.";
    RestartAfterConnect: "最初の接続は済んでいます。次は bluetooth サービスを再起動してください。", "The first connection is already made. Now restart the bluetooth service.";
    RestartManuallyToConnect: "手動で再起動した後、［もう一度接続する］を選んでください。", "Restart the service yourself, then choose [Connect again].";
    FirstConnectPowerOff: "Bluetooth の電源を入れてから、［もう一度接続する］を選んでください。", "Turn Bluetooth on, then choose [Connect again].";
    FirstConnectSoon: "使用中だったデバイスをつなぎ直しています。終わりしだい、このデバイスに接続します。", "Reconnecting the devices that were in use. This device will be connected after that.";
    FirstConnectWait: "使用中だったデバイスをつなぎ直しています。終わるまでお待ちください。", "Reconnecting the devices that were in use. Please wait until this finishes.";
    FirstConnectQueued: "「{}」の接続を試しています。終わりしだい、このデバイスに接続します。先に［もう一度接続する］を選ぶと、その接続は中止します（後でもう一度試せます）。", "Connecting to \"{}\". This device will be connected after that. If you choose [Connect again] now, that attempt stops (you can try it again later).";
    OtherProcessing: "「{}」の処理が続いています。終わるまでお待ちください。", "\"{}\" is still being processed. Please wait until this finishes.";
    OtherConnecting: "「{}」の接続を試しています。ここで接続か再起動を始めると中止します（後でもう一度試せます）。", "Still connecting to \"{}\". Connecting or restarting here stops it (you can try again later).";
    FirstConnectPending: "まだ接続していません。デバイスの電源を入れて［もう一度接続する］を選んでください。", "Not connected yet. Turn the device on and choose [Connect again].";
    FirstConnectHelp: "電源が入っていても接続できなければ、Windows で使えるか確かめてください。デスクトップの Bluetooth 設定からも接続できます。", "If the device is on but does not connect, check that it works in Windows. You can also connect it from the Bluetooth settings of your desktop.";
    FirstConnectKeyRejected: "デバイスが鍵を受け付けません。", "The device rejected the key.";
    KeyRejectedHelp: "Windows でペアリングし直し、ファイルを使う場合は書き出し直してから、もう一度読み込んで書き込んでください。", "Pair it again in Windows. If you use an exported file, export it again. Then read the keys and write them once more.";
    FirstConnectNotFound: "Linux でこのデバイスが見つかりません。Bluetooth アダプターがつながっているか確かめてから、［もう一度接続する］を選んでください。", "This device was not found in Linux. Check that the Bluetooth adapter is plugged in, then choose [Connect again].";
    FirstConnectNotFoundManual: "Linux でこのデバイスが見つかりません。サービスを再起動したか、アダプターがつながっているかを確かめて、［もう一度接続する］を選んでください。", "This device was not found in Linux. Check that the service was restarted and the adapter is plugged in, then choose [Connect again].";
    FirstConnectManually: "アプリから接続できません。デスクトップの Bluetooth 設定から接続してください。", "The app cannot connect this device. Connect it from the Bluetooth settings of your desktop.";
    FirstConnectDone: "最初の接続が終わりました。", "The first connection is complete.";
    ConnectCommand: "設定から接続できなければ、次のコマンドを使います。", "If that does not work, use this command.";
    ServicesNotKept: "対応サービスの一覧は引き継げませんでした。", "The list of supported services could not be kept.";
    ServiceRestarted: "bluetooth サービスを再起動しました。", "The bluetooth service was restarted.";
    RestartedLater: "その後、bluetooth サービスは再起動されました。", "The bluetooth service was restarted after that.";
    ServiceSkipped: "再起動していません。新しい設定は、bluetooth サービスを再起動するまで使われません。早めに再起動してください。", "Not restarted. The new settings are not used until the bluetooth service restarts. Restart it soon.";
    ServiceUnknown: "補助コマンドが途中で終了したため、サービスの状態が分かりません。新しい設定を使うには、再起動が必要です。", "The state of the service is unknown because the helper program stopped partway. A restart is needed to use the new settings.";
    ServiceNotNeeded: "書き込んだものがないため、再起動していません。", "Not restarted because nothing was written.";
    ServiceStopFailed: "bluetooth サービスを停止できなかったため、書き込みませんでした。サービスは動いています。", "The bluetooth service could not be stopped, so nothing was written. The service is running.";
    ServiceStopFailedOnly: "停止の確認はできませんでしたが、bluetooth サービスの再起動はできました。", "The stop could not be confirmed, but the bluetooth service was restarted.";
    ServiceStartFailed: "bluetooth サービスを起動できませんでした。", "The bluetooth service could not be started.";
    StartRetryScheduled: "約 3 分以内に、もう一度自動で起動を試みます。", "The system will try to start it again automatically within about 3 minutes.";
    PowerNotRestored: "Bluetooth アダプターの電源が戻りません。デスクトップの Bluetooth 設定で電源を入れてください。", "The Bluetooth adapter did not turn back on. Turn it on in the Bluetooth settings of your desktop.";
    PowerChecking: "電源と接続の状態を確かめています。", "Checking the adapter power and connections.";
    Reconnecting: "接続し直しています", "Reconnecting";
    Reconnected: "接続しました", "Connected";
    WakeDevice: "戻りません", "Not reconnected yet";
    WakeDeviceHelp: "戻らないデバイスは、キーを押すか、電源を入れ直してください。", "If a device does not come back, press a key on it or turn it off and on.";
    ConnectWaiting: "順番待ち", "Waiting in line";
    ConnectNotYet: "まだ接続していません", "Not connected yet";
    Connecting: "接続を試しています", "Connecting";
    ConnectReady: "デバイス側から接続してください", "Connect from the device";
    ConnectFailed: "応答がありません", "No response";
    ConnectKeyRejected: "鍵が受け付けられません", "The key was rejected";
    ConnectPowerOff: "Bluetooth の電源が切れています", "Bluetooth is turned off";
    ConnectNotFound: "Linux で見つかりません", "Not found in Linux";
    ConnectUnavailable: "アプリから接続できません", "Cannot connect from this app";
    RestartNowNote: "［サービスを再起動］を選ぶと、すべての Bluetooth デバイスが一度切断されます。", "[Restart service] temporarily disconnects all Bluetooth devices.";

    // エラー
    ErrNotFound: "指定された場所が見つかりません。", "The location was not found.";
    ErrPermission: "読み取る権限がありません。", "You do not have permission to read this location.";
    ErrIo: "読み取り中にエラーが起きました。", "An error occurred while reading.";
    ErrNotAWindowsDrive: "Windows のドライブではないようです。", "This does not look like a Windows drive.";
    ErrNotAHive: "SYSTEM ハイブのファイルではありません。", "This is not a SYSTEM hive file.";
    ErrNotARegFile: "対応している .reg ファイルではありません。", "This is not a supported .reg file.";
    ErrCorrupt: "ファイルの内容が壊れています。", "The file is damaged.";
    ErrTooLarge: "ファイルが大きすぎます。", "The file is too large.";
    ErrNoKeys: "Bluetooth の接続情報が見つかりません。", "No Bluetooth pairing keys were found.";
    ErrControlSet: "Windows の設定のうち、どれを使えばよいか決められません。", "Could not determine which Windows configuration to use.";
    ErrAuthCancelled: "認証が取り消されました。何も書き込んでいません。", "Authentication was canceled. Nothing was written.";
    ErrAuthFailed: "認証されなかったか、補助コマンドを起動できませんでした。何も書き込んでいません。", "Authentication failed, or the helper program could not be started. Nothing was written.";
    ErrNoElevator: "管理者の権限で実行する手段が見つかりません。", "No command for getting administrator rights was found.";
    ErrHelperMissing: "補助コマンド dualbooth-helper を起動できません。", "The helper program dualbooth-helper could not be started.";
    ErrHelperVersion: "補助コマンドの版が、このアプリと合いません。何も書き込んでいません。", "The helper program is a different version from this app. Nothing was written.";
    ErrHelperDied: "補助コマンドが途中で終了しました。どこまで書き込めたかは分かりません。", "The helper program stopped partway. It is unknown how much was written.";
    ErrBusy: "前の処理が続いています。何も書き込んでいません。", "The previous operation is still running. Nothing was written.";
    ErrPrepare: "書き込みの準備に失敗しました。何も書き込んでいません。", "Could not prepare for writing. Nothing was written.";
    ErrRejected: "補助コマンドが内容を受け付けませんでした。何も書き込んでいません。", "The helper program did not accept the request. Nothing was written.";
    ErrUnsafePath: "Bluetooth の設定の保存場所にシンボリックリンクなどがあるため、安全のため中止しました。何も書き込んでいません。", "Stopped for safety because the Bluetooth settings directory contains a symbolic link or something else unsafe. Nothing was written.";
    ErrSandboxDir: "DUALBOOTH_SANDBOX に、既にあるディレクトリを指定してください", "DUALBOOTH_SANDBOX must name an existing directory";
    ErrTerminal: "端末を操作できませんでした", "Could not control the terminal";

    // エラーのとき、次にできること
    HeadingNext: "次にできること", "What you can do";
    HintCheckPath: "綴りと、ドライブがマウントされているかを確かめてください。", "Check the spelling and whether the drive is mounted.";
    HintPermission: "ファイルの権限を変えるか、読める場所に写してから指定してください。", "Change the file permissions, or copy the file somewhere you can read.";
    HintIo: "ドライブの状態を確かめてから、やり直してください。", "Check the drive, then try again.";
    HintDrive: "中に Windows フォルダーがある場所を指定してください。BitLocker を使っている場合は、解除してからマウントしてください。", "Choose the location that contains the Windows folder. If the drive uses BitLocker, unlock it before mounting.";
    HintOtherMethod: "取得手順（?）を見て、正しいファイルを指定してください。方法を選び直すこともできます。", "See the how-to (?) and choose the right file. You can also choose another method.";
    HintRecreate: "ファイルを作り直すか、別の方法を試してください。", "Create the file again, or try another method.";
    HintNoKeys: "書き出した範囲に Bluetooth の情報が含まれていないか、Windows にペアリング済みのデバイスがありません。「C ドライブを直接読む」方法を試してください。", "The exported part has no Bluetooth information, or no device is paired in Windows. Try reading the C drive directly.";
    HintControlSet: "SYSTEM 全体か CurrentControlSet を書き出したファイルを使ってください。", "Use a file exported from all of SYSTEM or from CurrentControlSet.";
    HintAuth: "もう一度認証するか、閉じて内容を確かめてください。", "Authenticate again, or close this and review.";
    HintNoElevator: "pkexec、run0、sudo、doas のどれかを使えるようにしてください。", "Make sure that pkexec, run0, sudo or doas is available.";
    HintHelper: "dualbooth をインストールし直すか、このアプリと同じ場所に同じ版の dualbooth-helper を置いてください。", "Reinstall dualbooth, or put the same version of dualbooth-helper next to this app.";
    HintDied: "bluetooth サービスが止まっていれば、起動してください。このデバイスは、もう一度書き込めます。", "If the bluetooth service is stopped, start it. You can write this device again.";
    HintBusy: "しばらく待ってから、やり直してください。", "Wait a while, then try again.";
    HintNoSpace: "ディスクの空きが足りません。空きを増やしてから、やり直してください。", "The disk is full. Free some space, then try again.";
    HintReadOnly: "保存場所が読み取り専用です。書き込めるようにしてから、やり直してください。", "The Bluetooth settings directory is read-only. Make it writable, then try again.";
    HintPrepare: "/var/lib/bluetooth があり、書き込めることを確かめてください。", "Check that /var/lib/bluetooth exists and is writable.";
    HintRejected: "閉じて、書き込むデバイスを確かめてください。", "Close this and check the device to write.";
    HintUnsafePath: "/var/lib/bluetooth とその中に、リンクや、ほかの利用者が書き換えられる場所がないか確かめてください。", "Check that /var/lib/bluetooth contains no links and nothing that other users can change.";
    ErrorTarget: "読み込み元", "Location";
    ElevatorInUse: "認証に使うコマンド", "Command used to authenticate";
}

/// 取得手順の 1 項目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuideItem {
    Paragraph(TextId),
    /// 番号を付ける操作。
    Step(TextId),
    /// 折り返しも省略もせずに 1 行で示すコマンド。
    Command(&'static str),
    /// C ドライブの中の場所。`{}` はユーザー名。
    Path(&'static str),
}

/// 完全なシャットダウン。`/hybrid` を付けなければ、高速スタートアップの準備をしない。
pub const SHUTDOWN: &str = "shutdown /s /t 0";

pub fn guide(method: Method) -> &'static [GuideItem] {
    use GuideItem::{Command, Paragraph, Path, Step};
    use TextId::*;
    match method {
        Method::Drive => &[
            Paragraph(GuideDrivePermission),
            Step(GuideDriveShutdown),
            Command(SHUTDOWN),
            Step(GuideDriveMount),
            Step(GuideDriveSelect),
            Paragraph(GuideDriveNote),
        ],
        Method::Hive => &[
            Paragraph(GuideHivePermission),
            Step(GuideHiveOpen),
            Step(GuideHiveSave),
            Command(r#"reg save HKLM\SYSTEM "%USERPROFILE%\SYSTEM.hiv" /y"#),
            Step(GuideHiveSelect),
            Path("Users/{}/SYSTEM.hiv"),
            Paragraph(GuideDeleteFile),
        ],
        Method::Reg => &[
            Paragraph(GuideRegPermission),
            Step(GuideRegPsexec),
            Command("psexec -s -i cmd"),
            Step(GuideRegCd),
            Command(r"cd /d C:\Windows\Temp"),
            Step(GuideRegExport),
            Command(r"reg export HKLM\SYSTEM\CurrentControlSet\Services\BTHPORT\Parameters bt.reg"),
            Step(GuideRegSelect),
            Path("Windows/Temp/bt.reg"),
            Paragraph(GuideDeleteFile),
            Paragraph(GuidePsexecPage),
            Command("https://learn.microsoft.com/en-us/sysinternals/downloads/psexec"),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_non_empty_locale_decides() {
        let lang = |a: &str, b: &str, c: &str| {
            Lang::from_locale([a, b, c].map(|v| (v != "-").then(|| v.to_owned())))
        };
        assert_eq!(lang("-", "-", "ja_JP.UTF-8"), Lang::Ja);
        assert_eq!(lang("", "", "ja_JP.UTF-8"), Lang::Ja);
        assert_eq!(lang("C", "ja_JP.UTF-8", "ja_JP.UTF-8"), Lang::En);
        assert_eq!(lang("-", "ja", "en_US.UTF-8"), Lang::Ja);
        assert_eq!(lang("-", "-", "-"), Lang::En);
    }

    /// 写し忘れでも名前の変更でも起きるので、どちらの警告でも同じ直し方を示す。
    #[test]
    fn both_log_warnings_tell_how_to_copy_the_files() {
        for (lang, start) in [
            (Lang::Ja, "ハイブを写して"),
            (Lang::En, "If you are using a copy"),
        ] {
            let [missing, incomplete] = [TextId::StaleLogsMissing, TextId::StaleLogsIncomplete]
                .map(|id| {
                    let text = text(lang, id);
                    &text[text.find(start).expect("写し方がない")..]
                });
            assert_eq!(missing, incomplete);
        }
    }

    #[test]
    fn both_languages_take_the_same_values() {
        for &id in TextId::ALL {
            let count = |lang| text(lang, id).matches("{}").count();
            assert_eq!(count(Lang::Ja), count(Lang::En), "{id:?}");
            assert!(!text(Lang::Ja, id).is_empty() && !text(Lang::En, id).is_empty());
        }
    }
}
