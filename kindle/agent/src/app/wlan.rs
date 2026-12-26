//! Netlink messages only invalidate the snapshot. Never treat a change to
//! p2p0 or another interface as loss of the Kindle's stock station.
use rustix::net::{
    self, AddressFamily, RecvFlags, SocketFlags, SocketType, netlink::SocketAddrNetlink,
};
use std::{io, os::fd::OwnedFd};
use tokio::io::unix::AsyncFd;

pub(super) struct Changes(AsyncFd<OwnedFd>);

impl Changes {
    pub fn open() -> io::Result<Self> {
        let socket = net::socket_with(
            AddressFamily::NETLINK,
            SocketType::DGRAM,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )?;
        let groups = (libc::RTMGRP_LINK | libc::RTMGRP_IPV4_IFADDR) as u32;
        net::bind(&socket, &SocketAddrNetlink::new(0, groups))?;
        // SAFETY: the nonblocking socket has a single owner for its entire
        // registration. We only borrow it for nonblocking datagram reads.
        Ok(Self(unsafe { AsyncFd::register(socket)? }))
    }

    pub async fn changed(&self) -> io::Result<()> {
        loop {
            let mut ready = self.0.readable().await?;
            // We need only the wakeup. Read one datagram per turn so task
            // cancellation can never swallow an event before processing it.
            let read = ready.try_io(|fd| {
                let mut byte = [0u8; 1];
                net::recv(fd.get_ref(), &mut byte[..], RecvFlags::empty())
                    .map(|_| ())
                    .map_err(io::Error::from)
            });
            match read {
                Err(_) => continue,
                Ok(Err(e)) if e.raw_os_error() == Some(libc::ENOBUFS) => return Ok(()),
                Ok(result) => return result,
            }
        }
    }
}
