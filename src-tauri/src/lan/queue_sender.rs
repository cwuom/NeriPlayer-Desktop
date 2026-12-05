//! 队列快照和编辑可能超过单帧上限：按协议切片，每片等对端回执后再发下一片（对齐 Android LanQueueSender）

use std::collections::VecDeque;
use std::time::Duration;

use neri_lanltw::model::{LanMessage, LanQueueAck};
use neri_lanltw::queue_transfer;
use tokio::sync::mpsc;

const MAX_PENDING: usize = 32;
const ACK_TIMEOUT: Duration = Duration::from_secs(5);
const CHUNK_GAP: Duration = Duration::from_millis(25);

pub(crate) struct QueueSender {
    messages: mpsc::UnboundedSender<LanMessage>,
    acks: mpsc::UnboundedSender<LanQueueAck>,
    task: tokio::task::JoinHandle<()>,
}

impl QueueSender {
    /// `send` 返回 false 表示连接已不可用；`failure` 收到 QUEUE_LIMIT 或 NETWORK
    pub(crate) fn spawn(
        send: impl Fn(LanMessage) -> bool + Send + 'static,
        failure: impl Fn(&'static str) + Send + 'static,
    ) -> Self {
        let (messages, mut incoming) = mpsc::unbounded_channel::<LanMessage>();
        let (acks, mut ack_rx) = mpsc::unbounded_channel::<LanQueueAck>();
        let task = tokio::spawn(async move {
            let mut pending: VecDeque<LanMessage> = VecDeque::new();
            loop {
                if pending.is_empty() {
                    let Some(message) = incoming.recv().await else {
                        return;
                    };
                    enqueue(&mut pending, message);
                }
                while let Ok(message) = incoming.try_recv() {
                    enqueue(&mut pending, message);
                }
                let Some(message) = pending.pop_front() else {
                    continue;
                };
                let Ok(frames) = queue_transfer::frames(&message) else {
                    failure("QUEUE_LIMIT");
                    continue;
                };
                for frame in frames {
                    let chunk = frame.queue_chunk.clone();
                    if !send(frame) {
                        failure("NETWORK");
                        return;
                    }
                    let Some(chunk) = chunk else { continue };
                    let acknowledged = tokio::time::timeout(ACK_TIMEOUT, async {
                        while let Some(ack) = ack_rx.recv().await {
                            if ack.transfer_id == chunk.transfer_id && ack.index == chunk.index {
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
                    tokio::time::sleep(CHUNK_GAP).await;
                }
            }
        });
        Self {
            messages,
            acks,
            task,
        }
    }

    pub(crate) fn offer(&self, message: LanMessage) -> bool {
        !self.task.is_finished() && self.messages.send(message).is_ok()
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

/// 新快照覆盖还没发出的旧快照；积压过多说明对端跟不上，丢弃最旧的编辑
fn enqueue(pending: &mut VecDeque<LanMessage>, message: LanMessage) {
    if message.r#type == "LAN_QUEUE_STATE" {
        pending.retain(|queued| queued.r#type != "LAN_QUEUE_STATE");
    }
    if pending.len() >= MAX_PENDING {
        pending.pop_front();
    }
    pending.push_back(message);
}

#[cfg(test)]
mod tests {
    use super::enqueue;
    use neri_lanltw::model::LanMessage;
    use std::collections::VecDeque;

    #[test]
    fn newer_queue_state_replaces_unsent_snapshot() {
        let mut pending = VecDeque::new();
        enqueue(
            &mut pending,
            LanMessage {
                revision: Some(1),
                ..LanMessage::new("LAN_QUEUE_STATE")
            },
        );
        enqueue(&mut pending, LanMessage::new("LAN_QUEUE_EDIT"));
        enqueue(
            &mut pending,
            LanMessage {
                revision: Some(2),
                ..LanMessage::new("LAN_QUEUE_STATE")
            },
        );
        let kinds: Vec<_> = pending
            .iter()
            .map(|m| (m.r#type.as_str(), m.revision))
            .collect();
        assert_eq!(
            kinds,
            [("LAN_QUEUE_EDIT", None), ("LAN_QUEUE_STATE", Some(2))]
        );
    }
}
