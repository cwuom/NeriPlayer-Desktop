//! 队列快照和编辑可能超过单帧上限：按协议切片，每片等对端回执后再发下一片（对齐 Android LanQueueSender）

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use neri_lanltw::model::{LanMessage, LanQueueAck};
use neri_lanltw::queue_transfer::{self, MAX_ENTRIES};
use tokio::sync::{mpsc, Notify};

const ACK_TIMEOUT: Duration = Duration::from_secs(5);
/// 房主每秒只收 60 条消息，超过就断开；切片和一条接一条的编辑都要隔开发
const FRAME_GAP: Duration = Duration::from_millis(25);

#[derive(Default)]
struct Pending {
    messages: Mutex<VecDeque<LanMessage>>,
    added: Notify,
}

impl Pending {
    fn messages(&self) -> MutexGuard<'_, VecDeque<LanMessage>> {
        self.messages.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 新快照覆盖还没发出的旧快照；放不下时返回 false，不挤掉前面的编辑
    fn push(&self, message: LanMessage) -> bool {
        let mut messages = self.messages();
        if message.r#type == "LAN_QUEUE_STATE" {
            messages.retain(|queued| queued.r#type != "LAN_QUEUE_STATE");
        }
        if messages.len() >= MAX_ENTRIES {
            return false;
        }
        messages.push_back(message);
        drop(messages);
        self.added.notify_one();
        true
    }

    async fn next(&self) -> LanMessage {
        loop {
            let message = self.messages().pop_front();
            match message {
                Some(message) => return message,
                None => self.added.notified().await,
            }
        }
    }
}

pub(crate) struct QueueSender {
    pending: Arc<Pending>,
    acks: mpsc::UnboundedSender<LanQueueAck>,
    task: tokio::task::JoinHandle<()>,
}

impl QueueSender {
    /// `send` 返回 false 表示连接已不可用；`failure` 收到 QUEUE_LIMIT 或 NETWORK
    pub(crate) fn spawn(
        send: impl Fn(LanMessage) -> bool + Send + 'static,
        failure: impl Fn(&'static str) + Send + 'static,
    ) -> Self {
        let pending = Arc::new(Pending::default());
        let (acks, mut ack_rx) = mpsc::unbounded_channel::<LanQueueAck>();
        let waiting = Arc::clone(&pending);
        let task = tokio::spawn(async move {
            loop {
                let message = waiting.next().await;
                let Ok(frames) = queue_transfer::frames(&message) else {
                    failure("QUEUE_LIMIT");
                    continue;
                };
                for frame in frames {
                    let chunk = frame.queue_chunk.clone();
                    let edit = frame.r#type == "LAN_QUEUE_EDIT";
                    if !send(frame) {
                        failure("NETWORK");
                        return;
                    }
                    if let Some(chunk) = chunk {
                        let acknowledged = tokio::time::timeout(ACK_TIMEOUT, async {
                            while let Some(ack) = ack_rx.recv().await {
                                if ack.transfer_id == chunk.transfer_id && ack.index == chunk.index
                                {
                                    return true;
                                }
                            }
                            false
                        })
                        .await
                        .unwrap_or(false);
                        if !acknowledged {
                            failure("NETWORK");
                            return;
                        }
                    } else if !edit {
                        continue;
                    }
                    tokio::time::sleep(FRAME_GAP).await;
                }
            }
        });
        Self {
            pending,
            acks,
            task,
        }
    }

    /// 返回 false 表示没有收下：连接已不可用，或者积压的编辑太多
    pub(crate) fn offer(&self, message: LanMessage) -> bool {
        !self.task.is_finished() && self.pending.push(message)
    }

    pub(crate) fn acknowledge(&self, ack: LanQueueAck) {
        let _ = self.acks.send(ack);
    }
}

impl Drop for QueueSender {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neri_lanltw::model::{LanQueueEdit, LanTrack};
    use std::time::Instant;

    fn insertion(id: i64) -> LanMessage {
        LanMessage {
            queue_edit: Some(LanQueueEdit {
                tracks: vec![LanTrack {
                    stable_key: format!("netease:{id}"),
                    ..LanTrack::default()
                }],
                ..LanQueueEdit::new("INSERT")
            }),
            ..LanMessage::new("LAN_QUEUE_EDIT")
        }
    }

    fn snapshot(revision: i64) -> LanMessage {
        LanMessage {
            revision: Some(revision),
            ..LanMessage::new("LAN_QUEUE_STATE")
        }
    }

    fn recording_sender() -> (QueueSender, mpsc::UnboundedReceiver<(LanMessage, Instant)>) {
        let (wire, sent) = mpsc::unbounded_channel();
        let sender = QueueSender::spawn(
            move |frame| wire.send((frame, Instant::now())).is_ok(),
            |code| panic!("unexpected failure {code}"),
        );
        (sender, sent)
    }

    #[tokio::test]
    async fn many_single_song_edits_all_leave_one_by_one_below_the_hosts_message_limit() {
        let (sender, mut sent) = recording_sender();
        let edits: Vec<_> = (0..60).map(insertion).collect();
        assert!(edits.iter().all(|edit| sender.offer(edit.clone())));

        let mut times = Vec::new();
        for edit in edits {
            let next = tokio::time::timeout(Duration::from_secs(5), sent.recv()).await;
            let (message, at) = next.expect("a song was dropped").unwrap();
            assert_eq!(message, edit);
            times.push(at);
        }
        assert!(times
            .windows(2)
            .all(|pair| pair[1] - pair[0] >= Duration::from_millis(20)));
    }

    #[tokio::test]
    async fn an_edit_that_no_longer_fits_is_refused_instead_of_pushing_out_an_earlier_one() {
        let (sender, mut sent) = recording_sender();
        // 发送任务还没有机会运行，全部排在队里
        for id in 0..2_000 {
            assert!(sender.offer(insertion(id)), "{id}");
        }
        assert!(!sender.offer(insertion(2_000)));
        assert_eq!(sent.recv().await.unwrap().0, insertion(0));
    }

    #[tokio::test]
    async fn newer_queue_state_replaces_unsent_snapshot() {
        let (sender, mut sent) = recording_sender();
        for message in [snapshot(1), insertion(1), snapshot(2)] {
            assert!(sender.offer(message));
        }
        assert_eq!(sent.recv().await.unwrap().0, insertion(1));
        assert_eq!(sent.recv().await.unwrap().0, snapshot(2));
    }
}
