use super::*;
use batch_flow::{Event as B, State as Batch};
use file_flow::{Event as F, State as FileState};
use link::{Event as L, State as Link};

#[test]
fn only_one_exchange_is_admitted_and_recovery_never_reopens_the_lost_link() {
    let mut m = link::new(Arc::default());
    m.handle(&L::Begin);
    assert_eq!(m.state(), &Link::Authenticating {});
    m.handle(&L::Authenticated);
    m.handle(&L::Begin);
    m.handle(&L::IdleExpired);
    m.handle(&L::Begin);
    assert_eq!(m.state(), &Link::Exchanging {});
    m.handle(&L::Finished);
    assert_eq!(m.state(), &Link::Ready {});
    m.handle(&L::Begin);
    m.handle(&L::Lost { recoverable: true });
    m.handle(&L::Begin);
    assert_eq!(m.state(), &Link::Recovering {});
    m.handle(&L::Finished);
    assert_eq!(m.state(), &Link::Closing {});
    m.handle(&L::Drained);
    m.handle(&L::Authenticated);
    assert_eq!(m.state(), &Link::Closed {});
}

#[test]
fn violation_limit_is_shared_across_online_states() {
    let mut m = link::new(Arc::default());
    for e in [L::Authenticated, L::Violation, L::Begin, L::Violation] {
        m.handle(&e);
    }
    assert_eq!(m.state(), &Link::Exchanging {});
    m.handle(&L::Violation);
    assert_eq!(m.state(), &Link::Closing {});
}

#[test]
fn resume_reconciles_one_file_then_requires_a_fresh_suffix_grant() {
    let mut m = batch_flow::new();
    m.handle(&B::Send);
    m.handle(&B::Prepared {
        count: 3,
        resume: true,
    });
    assert_eq!(m.state(), &Batch::Sending { resume: true });
    m.handle(&B::ItemSaved { remaining: 2 });
    assert_eq!(m.state(), &Batch::Offering {});
    m.handle(&B::ItemSaved { remaining: 1 });
    assert_eq!(m.state(), &Batch::Offering {});
    m.handle(&B::Approved);
    m.handle(&B::ItemSaved { remaining: 1 });
    assert_eq!(m.state(), &Batch::Sending { resume: false });
    m.handle(&B::ItemSaved { remaining: 0 });
    m.handle(&B::Failed("interrupted"));
    assert_eq!(m.state(), &Batch::Completed {});
}

#[test]
fn a_refused_offer_must_not_cancel_someone_elses_file() {
    for reason in ["busy", "conflict", "rejected", "resume_unavailable"] {
        let mut machine = batch_flow::new();
        machine.handle(&B::Send);
        machine.handle(&B::Prepared {
            count: 1,
            resume: false,
        });
        machine.handle(&B::Failed(reason));
        assert_eq!(machine.state(), &Batch::Failed { reason });
    }
}

#[test]
fn grant_is_consumed_in_order_and_invalidated_on_mismatch() {
    let mut m = batch_flow::new();
    m.handle(&B::Manifest);
    m.handle(&B::SpaceAvailable);
    assert_eq!(m.state(), &Batch::AwaitingApproval {});
    m.handle(&B::Accept);
    m.handle(&B::Offer { matches_next: true });
    assert_eq!(m.state(), &Batch::CheckingSpace {});
    m.handle(&B::SpaceAvailable);
    m.handle(&B::Offer { matches_next: true });
    assert_eq!(m.state(), &Batch::Receiving { approved: true });
    m.handle(&B::ItemSaved { remaining: 1 });
    m.handle(&B::Offer {
        matches_next: false,
    });
    m.handle(&B::Offer { matches_next: true });
    assert_eq!(m.state(), &Batch::Failed { reason: "mismatch" });
}

#[test]
fn disconnect_interrupts_network_waits_and_only_drains_local_work() {
    use file_flow::OnLoss::*;
    let mut tx = file_flow::new();
    for (event, action) in [
        (F::Send { resume: false }, Cancel),
        (F::Accept, Interrupt),
        (F::PipeReady, Interrupt),
        (F::DataFinished, Interrupt),
        (F::FinSent, Interrupt),
    ] {
        tx.handle(&event);
        assert_eq!(tx.state().on_loss(), action);
    }
    let mut rx = file_flow::new();
    for (event, action) in [
        (F::Receive { approved: true }, Cancel),
        (F::Staged, Interrupt),
        (F::PipeArrived, Interrupt),
        (F::PipeReady, FlushPrefix),
        (F::DataFinished, FinishPublication),
    ] {
        rx.handle(&event);
        assert_eq!(rx.state().on_loss(), action);
    }
}

#[test]
fn only_a_resume_can_skip_the_pipe_and_only_a_receipt_confirms_a_send() {
    for resume in [false, true] {
        let mut m = file_flow::new();
        m.handle(&F::Send { resume });
        m.handle(&F::AlreadySaved);
        if !resume {
            assert_eq!(m.state(), &FileState::Offering { resume });
            for e in [
                F::Accept,
                F::PipeReady,
                F::Receipt,
                F::DataFinished,
                F::FinSent,
                F::Published,
            ] {
                m.handle(&e);
            }
            assert_eq!(m.state(), &FileState::AwaitingReceipt {});
            m.handle(&F::Receipt);
        }
        m.handle(&F::Failed("cancelled"));
        assert_eq!(m.state(), &FileState::Completed {});
    }
}

#[test]
fn early_pipe_and_late_approval_cannot_bypass_consent() {
    let mut m = file_flow::new();
    for e in [
        F::Receive { approved: false },
        F::PipeArrived,
        F::Staged,
        F::PipeReady,
    ] {
        m.handle(&e);
    }
    assert_eq!(m.state(), &FileState::AwaitingApproval {});
    m.handle(&F::Failed("expired"));
    m.handle(&F::Accept);
    assert_eq!(
        m.state(),
        &FileState::Failed {
            reason: "expired",
            may_have_saved: false
        }
    );
}

#[test]
fn lost_cancel_reply_only_leaves_delivery_unknown_once_fin_is_possible() {
    for reason in ["cancelled", "io", "expired"] {
        let steps = [
            F::Send { resume: false },
            F::Accept,
            F::PipeReady,
            F::DataFinished,
            F::FinSent,
        ];
        for n in 1..=steps.len() {
            let mut m = file_flow::new();
            for e in &steps[..n] {
                m.handle(e);
            }
            assert_eq!(m.state().may_have_saved(), n >= 4);
            m.handle(&F::Failed(reason));
            assert_eq!(m.state().may_have_saved(), n >= 4);
        }
    }
    let mut m = file_flow::new();
    m.handle(&F::Send { resume: true });
    m.handle(&F::Failed("io"));
    assert!(m.state().may_have_saved());
}

#[test]
fn cancelled_publication_cannot_become_saved() {
    let mut m = file_flow::new();
    for e in [
        F::Receive { approved: true },
        F::Staged,
        F::PipeArrived,
        F::PipeReady,
        F::DataFinished,
    ] {
        m.handle(&e);
    }
    assert_eq!(m.state(), &FileState::Verifying {});
    m.handle(&F::CancelPending);
    m.handle(&F::Published);
    assert_eq!(m.state(), &FileState::Cancelling {});
    m.handle(&F::Failed("io"));
    assert_eq!(m.state(), &FileState::Cancelled { after_fin: false });
}

#[tokio::test(start_paused = true)]
async fn storage_preparation_shares_the_offer_deadline() {
    let until = Instant::now() + 65 * SECOND;
    tokio::time::advance(59 * SECOND).await;
    let (ready, started) = tokio::sync::oneshot::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let task = tokio::spawn(prepare_until(until, move || {
        ready.send(()).unwrap();
        blocked.recv_timeout(5 * SECOND).map_err(|_| "stalled")
    }));
    started.await.unwrap();
    tokio::time::advance(7 * SECOND).await;
    assert_eq!(task.await.unwrap(), Err("expired"));
    release.send(()).unwrap();
    assert_eq!(
        prepare_until::<()>(until, || panic!("started after deadline")).await,
        Err("expired")
    );
}

#[test]
fn violations_are_counted_across_both_actors() {
    let strikes = Arc::default();
    let mut tx = link::new(Arc::clone(&strikes));
    let mut rx = link::new(strikes);
    for actor in [&mut tx, &mut rx] {
        actor.handle(&L::Authenticated);
        actor.handle(&L::Violation);
        assert_eq!(actor.state(), &Link::Ready {});
    }
    tx.handle(&L::Violation);
    assert_eq!(tx.state(), &Link::Closing {});
}
