//! デバイスごとの結果の記録と、そこから決まる案内。入出力も画面の状態も持たない。

use std::collections::BTreeMap;

use dualbooth_core::protocol::{
    DeviceResult, PowerResult, ReconnectResult, ServiceResult, ServicesResult,
};
use dualbooth_core::{BdAddr, ConnectState, DeviceKind, Source};

use super::DeviceId;
use crate::text::TextId;

/// 最後に成功した書き込み。その後の書き込みに失敗しても、この設定が残っている。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Success {
    pub result: DeviceResult,
    pub services: Option<ServicesResult>,
}

impl Success {
    /// 自動では接続されないか。対応サービスの一覧がないと、待ち受けの対象にならない。
    pub fn needs_first_connection(self) -> bool {
        self.result == DeviceResult::Created || self.services != Some(ServicesResult::Kept)
    }

    pub fn has_dropped_services(self) -> bool {
        matches!(
            self.services,
            Some(ServicesResult::DroppedInvalid | ServicesResult::DroppedKind)
        )
    }
}

/// 1 回の置き換えの前の設定への戻し方。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Undo {
    /// バックアップを置いた、日時のディレクトリ。
    pub directory: String,
    pub script: String,
}

/// 1 台の、書き込みから最初の接続までの記録。鍵は含めない。
///
/// 別の場所を読み込んでも示せるよう、名前と読み込み元も、書き込んだ時点のものを持つ。
#[derive(Debug, Clone)]
pub(crate) struct Record {
    pub name: Option<String>,
    pub kind: DeviceKind,
    pub source: Option<Source>,
    /// 最後の書き込み。`None` は、途中で終わって分からない。
    pub result: Option<DeviceResult>,

    // 最後の実行について。
    /// 再起動の結果と、起動の予約の有無。
    pub service: Option<(ServiceResult, bool)>,
    /// 補助コマンドが、最後まで進まずに終わった。
    pub has_died: bool,
    /// 再起動だけの実行だった。
    pub was_restart_only: bool,
    /// その後に再起動が成功し、再起動が要らなくなった。
    pub was_restarted_later: bool,

    pub success: Option<Success>,
    /// 成功した書き込みの順。
    order: u32,
    /// 書いた設定が、まだ読まれていない。
    pub needs_restart: bool,
    /// このアプリが新しく登録した。その後のバックアップは、利用者の元の設定ではない。
    pub was_created_here: bool,
    /// 古い順。
    pub undos: Vec<Undo>,

    pub connect: ConnectState,
    /// 途中でやめた後、まだ始め直していない。
    pub is_interrupted: bool,
    /// 最後に試した接続。書き込んだ後にまだ試していなければ `None`。
    pub session: Option<u32>,
    pub power: Option<PowerResult>,
    /// 最後の実行のときに使用中だったデバイスの復帰。
    pub reconnect: Vec<(BdAddr, ReconnectResult)>,
}

impl Record {
    pub fn new(name: Option<String>, kind: DeviceKind, source: Option<Source>) -> Self {
        Self {
            name,
            kind,
            source,
            result: None,
            service: None,
            has_died: false,
            was_restart_only: false,
            was_restarted_later: false,
            success: None,
            order: 0,
            needs_restart: false,
            was_created_here: false,
            undos: Vec::new(),
            connect: ConnectState::Waiting,
            is_interrupted: false,
            session: None,
            power: None,
            reconnect: Vec::new(),
        }
    }

    pub fn is_written(&self) -> bool {
        matches!(
            self.result,
            Some(DeviceResult::Created | DeviceResult::Replaced)
        )
    }

    /// 最初の接続の対象か。
    pub fn is_target(&self) -> bool {
        self.success.is_some_and(Success::needs_first_connection)
    }

    /// 最初の接続の対象で、まだ済んでいないか。
    pub fn is_unconnected(&self) -> bool {
        self.is_target() && !self.connect.is_done()
    }

    pub fn service_result(&self) -> Option<ServiceResult> {
        self.service.map(|(result, _)| result)
    }

    /// 最後の実行の途中で終わり、その後も、サービスの再起動に成功していない。
    pub fn is_unsettled(&self) -> bool {
        let has_restarted = matches!(
            self.service_result(),
            Some(ServiceResult::Restarted | ServiceResult::StopFailed)
        );
        self.has_died && !has_restarted && !self.was_restarted_later
    }

    /// 前の接続の経過は、新しい設定には当てはまらない。
    pub fn forget_connection(&mut self) {
        self.connect = ConnectState::Waiting;
        self.is_interrupted = false;
        self.session = None;
    }

    /// 日時のディレクトリの記録。まだなければ足す。
    pub fn undo_mut(&mut self, directory: &str) -> &mut Undo {
        let index = self.undos.iter().position(|u| u.directory == directory);
        let index = index.unwrap_or_else(|| {
            self.undos.push(Undo {
                directory: directory.to_owned(),
                // 補助コマンドは置き換える前に作るので、場所が届く前に終わっても使える。
                script: format!("{directory}/restore.sh"),
            });
            self.undos.len() - 1
        });
        &mut self.undos[index]
    }
}

/// サービスが動いていないか、分からない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServiceDown {
    StartFailed {
        retry_scheduled: bool,
    },
    /// 再起動の途中で、補助コマンドが終わった。
    Unknown,
}

/// 書き込んだ設定を読ませるための再起動が、まだ要るか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartNeed {
    Needed,
    /// systemd がなく、手動で再起動したかどうかが分からない。
    Unknown,
    NotNeeded,
}

/// 1 台について、利用者が今すること。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NextStep {
    Restart,
    /// 最初の接続は済んでいるので、再起動だけでよい。
    RestartOnly,
    /// 対応サービスを引き継いだので、最初の接続は要らない。
    NoFirstConnect,
    Done,
    /// この 1 台を試している。
    TurnDeviceOn,
    /// 補助コマンドが、使用中だったデバイスをつなぎ直している。終わると自動で接続を始める。
    WaitForHelper,
    /// 別の 1 台を試している。終わると自動で接続を始める。
    WaitInLine(DeviceId),
    /// 補助コマンドが、この 1 台のために動いている。終わっても自動では始まらない。
    WaitForOwnRun,
    /// 補助コマンドが、別の 1 台のために動いている。同じ。
    WaitForOtherRun(DeviceId),
    TurnPowerOn,
    ConnectManually,
    FixKey,
    FixAdapter,
    ConnectAgain,
}

/// 一覧の「状態」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowState {
    Writing,
    Connecting,
    Waiting,
    Finishing,
    NeedsRestart,
    ResultUnknown,
    NotWritten,
    Unconnected,
    Done,
    /// 記録がなく、書き込めない。
    Unwritable,
    Untouched,
}

/// 今動いているもの。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Activity<'a> {
    pub systemd: bool,
    /// 補助コマンドの対象と、サービスの結果が届いたか。
    pub run: Option<(DeviceId, bool)>,
    /// 最初の接続を試しているデバイス。
    pub attempt: Option<DeviceId>,
    /// 自動で接続する順番待ち。
    pub queue: &'a [DeviceId],
}

#[derive(Debug, Default)]
pub(crate) struct Records {
    devices: BTreeMap<DeviceId, Record>,
    pub service_down: Option<ServiceDown>,
    last_order: u32,
}

impl Records {
    pub fn get(&self, id: DeviceId) -> Option<&Record> {
        self.devices.get(&id)
    }

    pub fn get_mut(&mut self, id: DeviceId) -> Option<&mut Record> {
        self.devices.get_mut(&id)
    }

    pub fn entry(&mut self, id: DeviceId, new: impl FnOnce() -> Record) -> &mut Record {
        self.devices.entry(id).or_insert_with(new)
    }

    /// アドレス順。
    pub fn iter(&self) -> impl Iterator<Item = (DeviceId, &Record)> {
        self.devices.iter().map(|(&id, record)| (id, record))
    }

    /// 成功した書き込みを記録する。書き直したら、対象かどうかも、済んだかどうかも決め直す。
    pub fn succeed(&mut self, id: DeviceId, success: Success) {
        self.last_order += 1;
        if let Some(record) = self.devices.get_mut(&id) {
            record.success = Some(success);
            record.order = self.last_order;
            record.needs_restart = true;
            record.forget_connection();
        }
    }

    pub fn clear_power(&mut self) {
        for record in self.devices.values_mut() {
            record.power = None;
        }
    }

    /// アダプターの電源が戻っていない。アダプターの話なので、どのデバイスにも関わる。
    pub fn is_power_lost(&self) -> bool {
        let mut records = self.devices.values();
        records.any(|r| r.power == Some(PowerResult::Timeout))
    }

    /// `run` のデバイスのための実行で、サービスの再起動に成功した。
    pub fn on_restarted(&mut self, run: DeviceId, systemd: bool) {
        let ids: Vec<DeviceId> = self.devices.keys().copied().collect();
        for id in ids {
            let was_needed = self.restart_need(id, systemd) != RestartNeed::NotNeeded;
            if let Some(record) = self.devices.get_mut(&id) {
                record.was_restarted_later |= was_needed && id != run;
                record.needs_restart = false;
                record.is_interrupted = false;
            }
        }
        self.service_down = None;
    }

    /// 最初の接続が済んだ。
    pub fn on_connected(&mut self, id: DeviceId, state: ConnectState, systemd: bool) {
        let Some(record) = self.devices.get_mut(&id) else {
            return;
        };
        record.connect = state;
        record.is_interrupted = false;
        self.on_returned(id.1);
        if systemd {
            return;
        }
        // つながったのだから、それまでに書いた設定は、手動の再起動で読まれている。
        let order = self.devices[&id].order;
        for record in self.devices.values_mut() {
            if record.needs_restart && record.order <= order {
                record.needs_restart = false;
                record.was_restarted_later = true;
            }
        }
    }

    /// 使用中だったデバイスが戻った。
    pub fn on_returned(&mut self, address: BdAddr) {
        let all = self.devices.values_mut().flat_map(|r| &mut r.reconnect);
        for (_, result) in all.filter(|(a, _)| *a == address) {
            *result = ReconnectResult::Connected;
        }
    }

    /// 自動で接続するデバイス。`run` を先頭に、残りを書いた順に並べる。
    pub fn queue(&self, run: Option<DeviceId>) -> Vec<DeviceId> {
        let is_ready = |id: &DeviceId, r: &Record| {
            r.is_unconnected() && !r.needs_restart && (r.session.is_none() || Some(*id) == run)
        };
        let mut waiting: Vec<(bool, u32, DeviceId)> = self
            .iter()
            .filter(|(id, r)| is_ready(id, r))
            .map(|(id, r)| (Some(id) != run, r.order, id))
            .collect();
        waiting.sort_unstable();
        waiting.into_iter().map(|(.., id)| id).collect()
    }

    pub fn restart_need(&self, id: DeviceId, systemd: bool) -> RestartNeed {
        let Some(record) = self.get(id) else {
            return RestartNeed::NotNeeded;
        };
        // サービスが止まっていれば、接続が済んだデバイスも使えない。
        if !record.needs_restart && self.service_down.is_none() {
            RestartNeed::NotNeeded
        } else if systemd || record.session.is_none() {
            RestartNeed::Needed
        } else if record.connect.is_done() {
            RestartNeed::NotNeeded
        } else {
            RestartNeed::Unknown
        }
    }

    /// 補助コマンドが終わったら、自動で接続を始めてよいか。
    pub fn can_connect_after(&self, run: DeviceId) -> bool {
        let service = self.get(run).and_then(Record::service_result);
        service == Some(ServiceResult::Restarted) && !self.is_power_lost()
    }

    /// 順番待ちで、待っていれば自動で試されるか。
    pub fn is_waiting(&self, id: DeviceId, activity: &Activity<'_>) -> bool {
        activity.queue.contains(&id)
            && (activity.attempt.is_some()
                || activity
                    .run
                    .is_some_and(|(run, has_result)| has_result && self.can_connect_after(run)))
    }

    /// 今することのうち、最初に当てはまるもの。なければ `None`。
    pub fn next_step(&self, id: DeviceId, activity: &Activity<'_>) -> Option<NextStep> {
        let record = self.get(id)?;
        record.success?;
        let need = self.restart_need(id, activity.systemd);
        let is_waiting = self.is_waiting(id, activity);
        Some(match (activity.attempt, activity.run) {
            _ if need == RestartNeed::Needed => {
                let step = if record.connect.is_done() {
                    NextStep::RestartOnly
                } else {
                    NextStep::Restart
                };
                return record.is_target().then_some(step);
            }
            _ if !record.is_target() => NextStep::NoFirstConnect,
            (_, Some(_)) if record.connect.is_done() => return None,
            _ if record.connect.is_done() => NextStep::Done,
            (Some(attempt), _) if attempt == id => NextStep::TurnDeviceOn,
            (_, Some(_)) if is_waiting => NextStep::WaitForHelper,
            (Some(attempt), _) if is_waiting => NextStep::WaitInLine(attempt),
            (_, Some((run, _))) if run == id => NextStep::WaitForOwnRun,
            (_, Some((run, _))) => NextStep::WaitForOtherRun(run),
            _ if self.is_power_lost() => NextStep::TurnPowerOn,
            _ => match record.connect {
                ConnectState::PowerOff => NextStep::TurnPowerOn,
                ConnectState::Unavailable => NextStep::ConnectManually,
                ConnectState::KeyRejected => NextStep::FixKey,
                ConnectState::NotFound => NextStep::FixAdapter,
                _ => NextStep::ConnectAgain,
            },
        })
    }

    /// 記録がなければ `Untouched`。
    pub fn row_state(&self, id: DeviceId, activity: &Activity<'_>) -> RowState {
        let Some(record) = self.get(id) else {
            return match activity.run {
                Some((run, _)) if run == id => RowState::Writing,
                _ => RowState::Untouched,
            };
        };
        let own_run = activity.run.filter(|&(run, _)| run == id);
        if own_run.is_some_and(|(_, has_result)| !has_result) {
            RowState::Writing
        } else if activity.attempt == Some(id) {
            RowState::Connecting
        } else if self.is_waiting(id, activity) {
            RowState::Waiting
        } else if own_run.is_some() {
            RowState::Finishing
        } else if self.restart_need(id, activity.systemd) == RestartNeed::Needed {
            RowState::NeedsRestart
        } else if record.result.is_none() {
            RowState::ResultUnknown
        } else if !record.is_written() {
            RowState::NotWritten
        } else if record.is_unconnected() {
            RowState::Unconnected
        } else {
            RowState::Done
        }
    }

    /// サービスについての文。別のデバイスの再起動で要らなくなった案内を残さないよう、
    /// 今の再起動の要否から決める。
    pub fn service_texts(&self, id: DeviceId, systemd: bool) -> Vec<TextId> {
        let Some(record) = self.get(id) else {
            return vec![];
        };
        match self.restart_need(id, systemd) {
            RestartNeed::Needed => match self.service_down {
                Some(ServiceDown::StartFailed { retry_scheduled }) => {
                    let retry = retry_scheduled.then_some(TextId::StartRetryScheduled);
                    [TextId::ServiceStartFailed]
                        .into_iter()
                        .chain(retry)
                        .collect()
                }
                Some(ServiceDown::Unknown) => vec![TextId::ServiceUnknown],
                None if record.has_died => vec![TextId::ServiceUnknown],
                None => vec![TextId::ServiceSkipped],
            },
            RestartNeed::Unknown => vec![TextId::RestartIfNotDone],
            RestartNeed::NotNeeded => match record.service_result() {
                Some(ServiceResult::Restarted) => vec![TextId::ServiceRestarted],
                Some(ServiceResult::StopFailed) if record.was_restart_only => {
                    vec![TextId::ServiceStopFailedOnly]
                }
                Some(ServiceResult::StopFailed) => vec![TextId::ServiceStopFailed],
                _ if record.was_restarted_later => vec![TextId::RestartedLater],
                Some(ServiceResult::Skipped) if !record.is_written() => {
                    vec![TextId::ServiceNotNeeded]
                }
                _ => vec![],
            },
        }
    }

    /// 終了すると失われる、終わっていない操作があるか。
    pub fn is_unfinished(&self, systemd: bool) -> bool {
        let is_left = |(id, record): (DeviceId, &Record)| {
            record.is_unconnected() || self.restart_need(id, systemd) == RestartNeed::Needed
        };
        self.service_down.is_some() || self.iter().any(is_left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ConnectState::{Connected, Failed, KeyRejected, NotFound, PowerOff, Ready, Unavailable};

    fn id(last: u8) -> DeviceId {
        let address = |last| BdAddr::new([0x0a, 0x1b, 0x2c, 0, 0, last]);
        (address(1), address(last))
    }

    fn records(ids: &[u8], services: Option<ServicesResult>) -> Records {
        let mut records = Records::default();
        for &last in ids {
            records.entry(id(last), || Record::new(None, DeviceKind::Classic, None));
            let result = if services.is_some() {
                DeviceResult::Replaced
            } else {
                DeviceResult::Created
            };
            records.succeed(id(last), Success { result, services });
            let record = records.get_mut(id(last)).unwrap();
            record.result = Some(result);
            record.service = Some((ServiceResult::Skipped, false));
        }
        records
    }

    /// 2 番のための実行で、再起動に成功したところ。
    fn restarted(ids: &[u8]) -> Records {
        let mut records = records(ids, None);
        let service = Some((ServiceResult::Restarted, false));
        records.get_mut(id(2)).unwrap().service = service;
        records.on_restarted(id(2), true);
        records
    }

    const IDLE: Activity<'static> = Activity {
        systemd: true,
        run: None,
        attempt: None,
        queue: &[],
    };

    #[test]
    fn the_need_for_a_restart_follows_what_is_known() {
        use RestartNeed::{Needed, NotNeeded, Unknown};
        let mut written = records(&[2], None);
        assert_eq!(written.restart_need(id(9), true), NotNeeded, "記録なし");
        for systemd in [true, false] {
            assert_eq!(written.restart_need(id(2), systemd), Needed);
        }
        // 接続を試したことは、systemd がないときだけ手がかりになる。
        written.get_mut(id(2)).unwrap().session = Some(1);
        assert_eq!(written.restart_need(id(2), true), Needed);
        assert_eq!(written.restart_need(id(2), false), Unknown);
        written.on_connected(id(2), Connected, false);
        assert_eq!(written.restart_need(id(2), false), NotNeeded);

        // サービスが動いていなければ、つながったものにも要る。
        let mut records = restarted(&[2, 3]);
        assert_eq!(records.restart_need(id(3), true), NotNeeded);
        records.on_connected(id(3), Connected, true);
        records.service_down = Some(ServiceDown::Unknown);
        assert_eq!(records.restart_need(id(2), true), Needed);
        assert_eq!(records.restart_need(id(3), true), Needed);
        assert!(records.is_unfinished(true));
        // 再起動が成功すれば、接続の記録が残っているので、完了に戻る。
        records.on_restarted(id(2), true);
        assert_eq!(records.restart_need(id(3), true), NotNeeded);
        assert_eq!(records.next_step(id(3), &IDLE), Some(NextStep::Done));
        assert!(!records.queue(None).contains(&id(3)));
    }

    /// 起動の失敗が残っている間は、どのデバイスの結果にも、原因と次にすることが出る。
    #[test]
    fn a_stopped_service_concerns_every_device() {
        use DeviceResult::{AlreadyExists, Created, Replaced};
        let services = [
            None,
            Some(ServiceResult::Restarted),
            Some(ServiceResult::Skipped),
            Some(ServiceResult::StopFailed),
            Some(ServiceResult::StartFailed),
        ];
        let successes = [
            None,
            Some((Created, None)),
            Some((Replaced, Some(ServicesResult::Kept))),
        ];
        let results = [
            None,
            Some(Created),
            Some(Replaced),
            Some(AlreadyExists),
            Some(DeviceResult::Failed),
        ];
        let connects = [ConnectState::Waiting, Failed, KeyRejected, Connected, Ready];
        for down in [
            ServiceDown::StartFailed {
                retry_scheduled: false,
            },
            ServiceDown::StartFailed {
                retry_scheduled: true,
            },
            ServiceDown::Unknown,
        ] {
            let expected = match down {
                ServiceDown::StartFailed { retry_scheduled } => {
                    let count = 1 + usize::from(retry_scheduled);
                    &[TextId::ServiceStartFailed, TextId::StartRetryScheduled][..count]
                }
                ServiceDown::Unknown => &[TextId::ServiceUnknown],
            };
            for service in services {
                for success in successes {
                    for result in results {
                        for connect in connects {
                            for flags in 0..8 {
                                let mut records = records(&[2], None);
                                records.service_down = Some(down);
                                let record = records.get_mut(id(2)).unwrap();
                                record.service = service.map(|s| (s, false));
                                record.success =
                                    success.map(|(result, services)| Success { result, services });
                                record.result = result;
                                record.connect = connect;
                                record.needs_restart = flags & 1 != 0;
                                record.has_died = flags & 2 != 0;
                                record.session = (flags & 4 != 0).then_some(1);
                                let context = format!("{down:?} {:?}", records.get(id(2)));
                                let need = records.restart_need(id(2), true);
                                assert_eq!(need, RestartNeed::Needed, "{context}");
                                let texts = records.service_texts(id(2), true);
                                assert_eq!(texts, expected, "{context}");
                                let row = records.row_state(id(2), &IDLE);
                                assert_eq!(row, RowState::NeedsRestart, "{context}");
                                let step = match success {
                                    Some((Created, _)) if connect.is_done() => {
                                        Some(NextStep::RestartOnly)
                                    }
                                    Some((Created, _)) => Some(NextStep::Restart),
                                    _ => None,
                                };
                                let actual = records.next_step(id(2), &IDLE);
                                assert_eq!(actual, step, "{context}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_queue_has_what_was_never_tried_in_the_order_of_writing() {
        let mut records = records(&[5, 3, 2, 4, 6], None);
        assert_eq!(records.queue(Some(id(2))), [], "再起動が要る");
        records.on_restarted(id(2), true);
        records.get_mut(id(3)).unwrap().session = Some(1);
        records.get_mut(id(4)).unwrap().connect = Ready;
        assert_eq!(records.queue(None), [id(5), id(2), id(6)]);
        // 今回の 1 台は、試したことがあっても先頭に入る。
        assert_eq!(records.queue(Some(id(3))), [id(3), id(5), id(2), id(6)]);
    }

    #[test]
    fn the_next_step_is_the_first_that_applies() {
        use NextStep::*;
        let queue = [id(2), id(3)];
        let step = |change: &dyn Fn(&mut Records), activity: Activity<'_>| {
            let mut records = restarted(&[2, 3]);
            change(&mut records);
            records.next_step(id(3), &activity)
        };
        let state = |state| move |r: &mut Records| r.get_mut(id(3)).unwrap().connect = state;
        let keep = |_: &mut Records| ();
        let run = |last| Activity {
            run: Some((id(last), true)),
            ..IDLE
        };
        let attempt = |last| Activity {
            attempt: Some(id(last)),
            ..IDLE
        };

        for (state_, expected) in [
            (ConnectState::Waiting, ConnectAgain),
            (Failed, ConnectAgain),
            (PowerOff, TurnPowerOn),
            (Unavailable, ConnectManually),
            (KeyRejected, FixKey),
            (NotFound, FixAdapter),
            (Connected, Done),
            (Ready, Done),
        ] {
            assert_eq!(step(&state(state_), IDLE), Some(expected), "{state_:?}");
        }
        // 前の試行の結果より、今動いているものを先に示す。
        assert_eq!(step(&state(PowerOff), attempt(3)), Some(TurnDeviceOn));
        assert_eq!(step(&state(Failed), run(3)), Some(WaitForOwnRun));
        assert_eq!(step(&state(Failed), run(2)), Some(WaitForOtherRun(id(2))));
        assert_eq!(step(&state(Connected), run(2)), None);
        // 待っていれば試される。
        let queued = |activity| Activity {
            queue: &queue,
            ..activity
        };
        assert_eq!(step(&keep, queued(run(2))), Some(WaitForHelper));
        assert_eq!(step(&keep, queued(attempt(2))), Some(WaitInLine(id(2))));
        let power = |last| {
            move |r: &mut Records| {
                r.get_mut(id(last)).unwrap().power = Some(PowerResult::Timeout);
            }
        };
        let waiting = step(&power(2), queued(run(2)));
        assert_eq!(waiting, Some(WaitForOtherRun(id(2))));
        assert_eq!(step(&power(2), queued(IDLE)), Some(TurnPowerOn));

        let needed = |r: &mut Records| r.get_mut(id(3)).unwrap().needs_restart = true;
        assert_eq!(step(&needed, IDLE), Some(Restart));
        let unwritten = |r: &mut Records| r.get_mut(id(3)).unwrap().success = None;
        assert_eq!(step(&unwritten, IDLE), None);

        // 対応サービスを引き継いだデバイス。
        let mut kept = records(&[2], Some(ServicesResult::Kept));
        assert_eq!(kept.next_step(id(2), &IDLE), None, "再起動は別に案内する");
        kept.on_restarted(id(2), true);
        assert_eq!(kept.next_step(id(2), &IDLE), Some(NoFirstConnect));
        assert!(!kept.is_unfinished(true));
    }

    #[test]
    fn the_row_shows_the_most_urgent_state() {
        let mut records = restarted(&[2, 3]);
        let queue = [id(3)];
        let row = |records: &Records, activity: Activity<'_>| records.row_state(id(3), &activity);
        let run = |last, has_result| Activity {
            run: Some((id(last), has_result)),
            ..IDLE
        };
        assert_eq!(row(&records, run(3, false)), RowState::Writing);
        assert_eq!(row(&records, run(3, true)), RowState::Finishing);
        assert_eq!(row(&records, run(2, true)), RowState::Unconnected);
        let waiting = Activity {
            queue: &queue,
            ..run(2, true)
        };
        assert_eq!(row(&records, waiting), RowState::Waiting);
        let stuck = Activity {
            queue: &queue,
            ..IDLE
        };
        assert_eq!(row(&records, stuck), RowState::Unconnected);
        let trying = Activity {
            attempt: Some(id(3)),
            ..IDLE
        };
        assert_eq!(row(&records, trying), RowState::Connecting);

        records.on_connected(id(3), Connected, true);
        assert_eq!(row(&records, IDLE), RowState::Done);
        for (result, expected) in [
            (Some(DeviceResult::Failed), RowState::NotWritten),
            (None, RowState::ResultUnknown),
        ] {
            records.get_mut(id(3)).unwrap().result = result;
            assert_eq!(row(&records, IDLE), expected);
        }
        records.get_mut(id(3)).unwrap().needs_restart = true;
        assert_eq!(row(&records, IDLE), RowState::NeedsRestart);
        assert_eq!(records.row_state(id(9), &IDLE), RowState::Untouched);
    }

    #[test]
    fn the_service_is_described_as_it_is_now() {
        use TextId::*;
        let texts = |records: &Records, last| records.service_texts(id(last), true);
        let mut written = records(&[2, 3], None);
        assert_eq!(texts(&written, 2), [ServiceSkipped]);
        written.get_mut(id(3)).unwrap().has_died = true;
        assert_eq!(texts(&written, 3), [ServiceUnknown]);
        for retry_scheduled in [false, true] {
            written.service_down = Some(ServiceDown::StartFailed { retry_scheduled });
            let count = 1 + usize::from(retry_scheduled);
            let expected = &[ServiceStartFailed, StartRetryScheduled][..count];
            assert_eq!(texts(&written, 2), expected);
        }
        written.service_down = Some(ServiceDown::Unknown);
        assert_eq!(texts(&written, 2), [ServiceUnknown]);
        written.get_mut(id(2)).unwrap().session = Some(1);
        written.service_down = None;
        assert_eq!(written.service_texts(id(2), false), [RestartIfNotDone]);

        // 別のデバイスのための再起動で、要らなくなった。
        written.get_mut(id(2)).unwrap().service = Some((ServiceResult::Restarted, false));
        written.on_restarted(id(2), true);
        assert_eq!(texts(&written, 2), [ServiceRestarted]);
        assert_eq!(texts(&written, 3), [RestartedLater]);
        assert!(!written.get(id(3)).unwrap().is_unsettled());

        for (service, was_restart_only, result, expected) in [
            (
                ServiceResult::StopFailed,
                true,
                None,
                Some(ServiceStopFailedOnly),
            ),
            (
                ServiceResult::StopFailed,
                false,
                Some(DeviceResult::Failed),
                Some(ServiceStopFailed),
            ),
            (
                ServiceResult::Skipped,
                false,
                Some(DeviceResult::AlreadyExists),
                Some(ServiceNotNeeded),
            ),
            (
                ServiceResult::Skipped,
                false,
                Some(DeviceResult::Created),
                None,
            ),
        ] {
            let mut records = restarted(&[2]);
            let record = records.get_mut(id(2)).unwrap();
            record.service = Some((service, false));
            record.was_restart_only = was_restart_only;
            record.result = result;
            assert_eq!(texts(&records, 2), Vec::from_iter(expected));
        }
    }

    #[test]
    fn a_connection_shows_that_earlier_settings_were_read() {
        let mut records = records(&[2, 3, 4], None);
        records.on_connected(id(3), Connected, false);
        let needs = |last| records.get(id(last)).unwrap().needs_restart;
        assert_eq!([2, 3, 4].map(needs), [false, false, true]);
        assert!(records.get(id(2)).unwrap().was_restarted_later);
        assert_eq!(records.queue(None), [id(2)]);
    }
}
