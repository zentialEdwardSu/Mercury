use peer_platform::{LeaseLoss, LocalInterfaceLease};
use std::{
    ffi::c_void,
    io::{self, Write as _},
    ptr,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Notify, oneshot};
use windows_sys::Win32::{
    Foundation::{HANDLE, NO_ERROR},
    NetworkManagement::IpHelper::{
        CancelMibChangeNotify2, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
        MIB_UNICASTIPADDRESS_ROW, NotifyIpInterfaceChange, NotifyUnicastIpAddressChange,
    },
    Networking::WinSock::AF_INET,
};

pub(in crate::host) async fn direct_lost(route: crate::host::worker::route::Direct) {
    let changed = Arc::new(Notify::new());
    let Ok(_guard) = LanChanges::subscribe(changed.clone()) else {
        // Subscription failure says nothing about the link.
        return std::future::pending().await;
    };
    let std::net::IpAddr::V4(address) = route.address else {
        return std::future::pending().await;
    };
    let index = route.index;
    loop {
        // Always take a fresh snapshot after subscribing. An event on the
        // former uplink (or another adapter) is not a disconnect.
        let result = tokio::task::spawn_blocking(move || {
            peer_platform_windows::windows_local_interfaces().map(|interfaces| {
                interfaces
                    .iter()
                    .any(|i| i.index == index && i.address == address)
            })
        })
        .await;
        if matches!(result, Ok(Ok(false))) {
            return;
        }
        changed.notified().await;
    }
}

pub(in crate::host) async fn next_lan(
    stop: &mut oneshot::Receiver<()>,
) -> Option<super::SelectedLan> {
    let changed = Arc::new(Notify::new());
    let subscription = LanChanges::subscribe(changed.clone());
    let notifications = subscription.is_ok().then_some(changed.as_ref());
    loop {
        if let Ok(Some(lan)) = tokio::task::spawn_blocking(super::automatic_lan).await {
            return Some(lan);
        }
        tokio::select! {
            biased;
            _ = &mut *stop => return None,
            _ = wait_for_change(notifications) => {}
        }
    }
}

pub(in crate::host) async fn watch_lan(
    lease: Option<Arc<dyn LocalInterfaceLease>>,
    ui: crate::host::Shared,
    mut stop: oneshot::Receiver<()>,
) {
    let changed = Arc::new(Notify::new());
    let subscription = LanChanges::subscribe(changed.clone());
    if let Err(error) = &subscription {
        let _ = writeln!(io::stderr(), "Could not subscribe to LAN changes ({error})");
    }
    let notifications = subscription.is_ok().then_some(changed.as_ref());
    if let Some(lease) = lease {
        let loss = lease.loss().clone();
        if !watch_loss(
            &loss,
            move || lease.refresh_loss(),
            notifications,
            &mut stop,
        )
        .await
        {
            return;
        }
    }
    // Lost SDK leases cannot become usable again. Leave BLE running while
    // offline, then reopen discovery once a replacement LAN actually exists.
    let available = wait_for_lan(notifications, &mut stop, || {
        super::automatic_lan().is_some_and(|lan| lan.lease.close().is_ok())
    })
    .await;
    if available {
        let mut model = ui.lock().unwrap();
        if !model.busy && !model.stopping && model.request.is_none() {
            model.restart = true;
            model.wake();
        }
    }
}

async fn wait_for_lan(
    changed: Option<&Notify>,
    stop: &mut oneshot::Receiver<()>,
    available: impl Fn() -> bool + Clone + Send + 'static,
) -> bool {
    loop {
        // Include changes between the initial snapshot and registration.
        match tokio::task::spawn_blocking(available.clone()).await {
            Ok(true) => return true,
            Err(_) => return false,
            Ok(false) => {}
        }
        tokio::select! {
            biased;
            _ = &mut *stop => return false,
            _ = wait_for_change(changed) => {}
        }
    }
}

async fn wait_for_change(changed: Option<&Notify>) {
    if let Some(changed) = changed {
        changed.notified().await;
    } else {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn watch_loss(
    loss: &LeaseLoss,
    refresh: impl Fn() + Clone + Send + 'static,
    changed: Option<&Notify>,
    stop: &mut oneshot::Receiver<()>,
) -> bool {
    let mut loss = loss.subscribe();
    while !*loss.borrow() {
        // The first check covers changes between opening the lease and subscribing.
        // Await the blocking check so shutdown completes before the lease closes.
        if tokio::task::spawn_blocking(refresh.clone()).await.is_err() {
            return false;
        }
        tokio::select! {
            biased;
            _ = &mut *stop => return false,
            _ = loss.wait_for(|lost| *lost) => return true,
            _ = wait_for_change(changed) => {}
        }
    }
    true
}

struct LanChanges {
    interface: HANDLE,
    address: HANDLE,
    changed: Arc<Notify>,
}

// SAFETY: these notification handles can be canceled from a different thread.
// The callbacks only share the thread-safe Notify and never own the handles.
unsafe impl Send for LanChanges {}

impl LanChanges {
    fn subscribe(changed: Arc<Notify>) -> io::Result<Self> {
        let mut subscription = Self {
            interface: ptr::null_mut(),
            address: ptr::null_mut(),
            changed,
        };
        let context = Arc::as_ptr(&subscription.changed).cast();
        // Changes on other adapters matter if they start using the lease's IP.
        // SAFETY: the guard keeps the callback context alive until both
        // registrations have been canceled. Windows writes the handles.
        let status = unsafe {
            NotifyIpInterfaceChange(
                AF_INET,
                Some(interface_changed),
                context,
                false,
                &raw mut subscription.interface,
            )
        };
        if status != NO_ERROR {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        // SAFETY: the guard owns the callback context and the output handle.
        let status = unsafe {
            NotifyUnicastIpAddressChange(
                AF_INET,
                Some(address_changed),
                context,
                false,
                &raw mut subscription.address,
            )
        };
        if status != NO_ERROR {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        Ok(subscription)
    }
}

impl Drop for LanChanges {
    fn drop(&mut self) {
        let mut failure = None;
        for handle in [self.interface, self.address] {
            if !handle.is_null() {
                // SAFETY: Windows assigned this handle to the guard, and this
                // code runs independently of the callbacks.
                let status = unsafe { CancelMibChangeNotify2(handle) };
                if status != NO_ERROR {
                    failure = Some(io::Error::from_raw_os_error(status as i32));
                }
            }
        }
        if let Some(error) = failure {
            // A failed cancellation may leave a live callback using the context.
            let _ = Arc::into_raw(self.changed.clone());
            let _ = writeln!(
                io::stderr(),
                "Could not unsubscribe from LAN changes ({error})"
            );
        }
    }
}

unsafe extern "system" fn interface_changed(
    context: *const c_void,
    _row: *const MIB_IPINTERFACE_ROW,
    _kind: MIB_NOTIFICATION_TYPE,
) {
    // SAFETY: LanChanges keeps the Notify at this address alive for the callback.
    unsafe { &*context.cast::<Notify>() }.notify_one();
}

unsafe extern "system" fn address_changed(
    context: *const c_void,
    _row: *const MIB_UNICASTIPADDRESS_ROW,
    _kind: MIB_NOTIFICATION_TYPE,
) {
    // SAFETY: LanChanges keeps the Notify at this address alive for the callback.
    unsafe { &*context.cast::<Notify>() }.notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{sync::mpsc, time::timeout};

    #[tokio::test]
    async fn unrelated_changes_do_not_restart_ble_before_lan_returns() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let ready = Arc::new(AtomicBool::new(false));
        let changed = Notify::new();
        let (_stop, mut stopped) = oneshot::channel();
        let (checked, mut checks) = mpsc::unbounded_channel();
        let monitor = wait_for_lan(Some(&changed), &mut stopped, {
            let ready = ready.clone();
            move || {
                let up = ready.load(Ordering::Acquire);
                checked.send(up).unwrap();
                up
            }
        });
        let exercise = async {
            assert_eq!(checks.recv().await, Some(false));
            changed.notify_one();
            assert_eq!(checks.recv().await, Some(false));
            ready.store(true, Ordering::Release);
            changed.notify_one();
            assert_eq!(checks.recv().await, Some(true));
        };
        timeout(Duration::from_secs(5), async {
            let (available, ()) = tokio::join!(monitor, exercise);
            assert!(available);
        })
        .await
        .unwrap();
    }

    #[test]
    fn unregistering_releases_the_callback_context() {
        let changed = Arc::new(Notify::new());
        let context = Arc::downgrade(&changed);
        let subscription = LanChanges::subscribe(changed).unwrap();
        assert!(context.upgrade().is_some());
        drop(subscription);
        assert!(context.upgrade().is_none());
    }

    #[tokio::test]
    async fn refreshes_on_windows_notifications_and_stops_after_loss() {
        let loss = LeaseLoss::default();
        let changed = Notify::new();
        let (refreshed, mut refreshes) = mpsc::unbounded_channel();
        let (_stop, mut stopped) = oneshot::channel();
        let monitor = watch_loss(
            &loss,
            move || refreshed.send(()).unwrap(),
            Some(&changed),
            &mut stopped,
        );
        let exercise = async {
            assert_eq!(refreshes.recv().await, Some(()));
            let context = ptr::from_ref(&changed).cast();
            // SAFETY: the callbacks only read the live Notify via the context.
            unsafe {
                interface_changed(context, ptr::null(), 0);
                address_changed(context, ptr::null(), 0);
            }
            assert_eq!(refreshes.recv().await, Some(()));
            loss.mark_lost();
        };
        timeout(Duration::from_secs(5), async {
            tokio::join!(monitor, exercise);
        })
        .await
        .unwrap();
        assert_eq!(
            refreshes.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        );
    }

    #[tokio::test]
    async fn waits_for_an_in_flight_check_on_shutdown() {
        let loss = LeaseLoss::default();
        let changed = Notify::new();
        let refresh_started = Arc::new(Notify::new());
        let (release, check_may_return) = std::sync::mpsc::channel::<()>();
        let check_may_return = Arc::new(std::sync::Mutex::new(check_may_return));
        let (stop, mut stopped) = oneshot::channel();
        let monitor = watch_loss(
            &loss,
            {
                let refresh_started = refresh_started.clone();
                move || {
                    refresh_started.notify_one();
                    let _ = check_may_return.lock().unwrap().recv();
                }
            },
            Some(&changed),
            &mut stopped,
        );
        tokio::pin!(monitor);
        timeout(Duration::from_secs(5), async {
            tokio::select! {
                _ = &mut monitor => panic!("monitor exited during refresh"),
                _ = refresh_started.notified() => {}
            }
            drop(stop);
            assert!(timeout(Duration::ZERO, &mut monitor).await.is_err());
            drop(release);
            monitor.await;
        })
        .await
        .unwrap();
    }
}
