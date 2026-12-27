//! The peer has one event stream. Only this dispatcher may read it. Replies
//! and pipe data are delivered by the SDK directly to the initiating actor.
use super::*;

/// The SDK must already have verified the current identity. An ephemeral
/// connection is never allowed to access a persistent forget or resume record.
pub struct ClientMode {
    pub invite: bool,
    pub ephemeral: bool,
    pub confirm: Box<dyn FnOnce() -> bool + Send>,
}

pub(super) struct Events {
    pub sending: bool,
    queue: mpsc::Receiver<Event>,
}

pub(super) async fn next(events: &mut Option<Events>, peer: &ConnectedPeer) -> Option<Event> {
    match events {
        Some(events) => events.queue.recv().await,
        None => peer.next_event().await,
    }
}

pub(super) fn route(peer: ConnectedPeer) -> (Events, Events) {
    let (send, outgoing) = mpsc::channel(128);
    let (receive, incoming) = mpsc::channel(128);
    tokio::spawn(async move {
        while let Some(event) = peer.next_event().await {
            let to_sender = match &event {
                Event::Notification(raw) => {
                    let Ok(v) = wire::parse(raw) else {
                        break;
                    };
                    if v["op"] == "idle" && send.try_send(Event::Notification(raw.clone())).is_err()
                    {
                        break;
                    }
                    v["op"] == "file.progress" || (v["op"] == "file.pause" && v["sender"] == false)
                }
                Event::Call(call) => {
                    wire::parse(call.payload()).is_ok_and(|v| v["op"] == "file.withdraw")
                }
                Event::Pipe(_) => false,
            };
            let target = if to_sender { &send } else { &receive };
            if target.try_send(event).is_err() {
                break;
            }
        }
        peer.close();
    });
    (
        Events {
            sending: true,
            queue: outgoing,
        },
        Events {
            sending: false,
            queue: incoming,
        },
    )
}
