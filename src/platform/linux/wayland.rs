mod capture;
mod codes;
mod portal;
mod receiver;

use crate::{
    i18n::Message,
    router::Shared,
    wire::{Packet, Screen},
};
use async_io::{block_on, Timer};
use futures_lite::{future, StreamExt};
use portal::Portal;
use reis::{
    async_io::EiConvertEventStream,
    ei,
    event::{Connection, DeviceCapability as Cap, EiEvent},
};
use std::{
    os::unix::net::UnixStream,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

type Result<T> = super::XResult<T>;

#[derive(Debug)]
struct Denied;
impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("permission denied")
    }
}
impl std::error::Error for Denied {}

enum Role {
    Capture(capture::Capture),
    Receive(receiver::Receiver),
}

pub(crate) struct Wayland {
    portal: Portal,
    context: ei::Context,
    conn: Connection,
    events: EiConvertEventStream,
    role: Role,
}

impl Wayland {
    pub fn open(host: bool, stop: &AtomicBool) -> std::result::Result<(Self, Screen), Message> {
        let result = block_on(async {
            let bus = zbus::Connection::session().await?;
            let result = future::or(
                async {
                    let portal = Portal::open(bus.clone(), host).await?;
                    future::or(Self::connect(portal, host), async {
                        Timer::after(Duration::from_secs(8)).await;
                        Err("timed out waiting for Wayland keyboard and pointer".into())
                    })
                    .await
                },
                async {
                    while !stop.load(Ordering::Acquire) {
                        Timer::after(Duration::from_millis(40)).await;
                    }
                    Err(Denied.into())
                },
            )
            .await;
            if result.is_err() {
                let _ = bus.close().await;
            }
            result
        });
        result.map_err(|err| {
            eprintln!("MouseAnywhere: Wayland setup: {err}");
            if err.is::<Denied>() {
                Message::WaylandDenied
            } else {
                Message::WaylandUnavailable(host)
            }
        })
    }

    async fn connect(portal: Portal, host: bool) -> Result<(Self, Screen)> {
        use ei::handshake::ContextType;
        let socket = UnixStream::from(portal.eis().await?);
        socket.set_nonblocking(true)?;
        let context = ei::Context::new(socket)?;
        let (conn, events) = context
            .handshake_async_io(
                "MouseAnywhere",
                if host {
                    ContextType::Receiver
                } else {
                    ContextType::Sender
                },
            )
            .await?;
        let role = if host {
            Role::Capture(capture::Capture::new(&portal).await?)
        } else {
            Role::Receive(receiver::Receiver::default())
        };
        let mut state = Self {
            portal,
            context,
            conn,
            events,
            role,
        };
        let size = loop {
            match &mut state.role {
                Role::Capture(c) => break c.size,
                Role::Receive(r) => {
                    if let Some(size) = r.screen() {
                        break size;
                    }
                }
            }
            let event = state.events.next().await.ok_or("EI disconnected")??;
            state.event(event, None)?;
            state.conn.flush()?;
        };
        if !(32..=65536).contains(&size.w) || !(32..=65536).contains(&size.h) {
            return Err("invalid Wayland screen".into());
        }
        Ok((state, size))
    }

    fn event(&mut self, event: EiEvent, router: Option<&Shared>) -> Result<()> {
        match event {
            EiEvent::Disconnected(_) | EiEvent::SeatRemoved(_) => return Err("EI closed".into()),
            EiEvent::SeatAdded(e) => {
                let pointer = match self.role {
                    Role::Capture(_) => Cap::Pointer.into(),
                    Role::Receive(_) => Cap::PointerAbsolute | Cap::Pointer,
                };
                e.seat
                    .bind_capabilities(pointer | Cap::Keyboard | Cap::Button | Cap::Scroll);
            }
            _ => match &mut self.role {
                Role::Capture(c) => {
                    if let Some(router) = router {
                        c.input(event, router);
                    }
                }
                Role::Receive(r) => r.event(event)?,
            },
        }
        Ok(())
    }

    pub fn send(&mut self, p: Packet) {
        if let Role::Receive(r) = &mut self.role {
            r.send(&self.conn, p);
        }
    }

    pub fn pump(&mut self, router: &Shared) -> std::result::Result<(), Message> {
        // Never leave control stuck on a remote screen if a compositor hangs.
        block_on(future::or(self.poll(router), async {
            Timer::after(Duration::from_secs(2)).await;
            Err("desktop portal stopped responding".into())
        }))
        .map_err(|err| {
            router.lock().unwrap().home();
            eprintln!("MouseAnywhere: Wayland session: {err}");
            Message::WaylandClosed
        })
    }

    async fn poll(&mut self, router: &Shared) -> Result<()> {
        if future::poll_once(self.portal.closed.next()).await.is_some() {
            return Err("permission revoked".into());
        }
        if let Role::Capture(c) = &mut self.role {
            while let Some(signal) = future::poll_once(self.portal.signals.next()).await {
                c.signal(&self.portal, signal.ok_or("portal closed")?, router)?;
            }
        }
        // The session loop polls at a fixed interval and does not await the
        // event stream between ticks. Drain its nonblocking socket explicitly
        // so that subsequent input and EOF cannot wait on a discarded waker.
        self.context.read()?;
        for _ in 0..256 {
            let Some(event) = future::poll_once(self.events.next()).await else {
                break;
            };
            self.event(event.ok_or("EI disconnected")??, Some(router))?;
        }
        self.conn.flush()?;
        if let Role::Capture(c) = &mut self.role {
            c.update(&self.portal, router).await?;
        }
        Ok(())
    }
}

impl Drop for Wayland {
    fn drop(&mut self) {
        self.send(Packet::Focus(false));
        let _ = self.conn.flush();
        self.portal.disconnect();
    }
}

#[cfg(test)]
mod tests;
