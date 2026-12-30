//! The peer has one event stream. Only this dispatcher may read it. Replies
//! and pipe data are delivered by the SDK directly to the initiating actor.
use super::*;

/// The SDK must already have verified the current identity. An ephemeral
/// connection is never allowed to access a persistent forget or resume record.
pub struct ClientMode {
    /// True when the SDK negotiated a new identity instead of resuming a pin.
    pub pairing: bool,
    pub invite: bool,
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

// Only a full queue is lossy. A closed actor still ends the connection.
fn snapshot(target: &mpsc::Sender<Event>, event: Event) -> bool {
    !matches!(
        target.try_send(event),
        Err(mpsc::error::TrySendError::Closed(_))
    )
}

pub(super) fn route(peer: ConnectedPeer) -> (Events, Events) {
    let (send, outgoing) = mpsc::channel(128);
    let (receive, incoming) = mpsc::channel(128);
    tokio::spawn(async move {
        while let Some(event) = peer.next_event().await {
            let to_sender = match &event {
                Event::Notification(raw) => match wire::parse(raw) {
                    Ok(v) if v["op"] == "idle" && wire::request(&v).is_ok() => {
                        // Heartbeats and progress are snapshots. A full actor queue
                        // already contains inbound activity.
                        if !snapshot(&send, Event::Notification(raw.clone()))
                            || !snapshot(&receive, event)
                        {
                            break;
                        }
                        continue;
                    }
                    Ok(v) if v["op"] == "file.progress" && wire::request(&v).is_ok() => {
                        if !snapshot(&send, event) {
                            break;
                        }
                        continue;
                    }
                    Ok(v) => v["op"] == "file.pause" && v["sender"] == false,
                    Err(_) => false, // The receiver accounts for a malformed notice once.
                },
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

#[test]
fn full_snapshot_queue_drops_samples_but_closed_queue_stops_routing() {
    let (tx, mut rx) = mpsc::channel(1);
    assert!(snapshot(&tx, Event::Notification(vec![1])));
    assert!(snapshot(&tx, Event::Notification(vec![2])));
    assert!(matches!(rx.try_recv(),Ok(Event::Notification(v)) if v==[1]));
    drop(rx);
    assert!(!snapshot(&tx, Event::Notification(vec![3])));
}
