//! Calls on the session bus from synchronous code, each with a time limit.
//!
//! zbus runs a connection's I/O on the thread that waits in `zbus::block_on`,
//! or on a helper thread while no thread does, so a connection made here can
//! be used from any thread.

use serde::Serialize;
use std::time::Duration;
use zbus::zvariant::{DynamicDeserialize, DynamicType};
use zbus::{Connection, Message};

/// A connection to the user's session bus.
#[derive(Clone)]
pub struct Bus(Connection);

impl Bus {
    /// Connects to the session bus, or returns `None` when there is none.
    pub fn session() -> Option<Self> {
        zbus::block_on(Connection::session()).ok().map(Self)
    }

    pub fn connection(&self) -> &Connection {
        &self.0
    }

    /// Calls a method and returns its reply, or `None` when the call failed
    /// or took longer than `timeout`.
    pub fn call<B>(
        &self,
        service: &str,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
        timeout: Duration,
    ) -> Option<Message>
    where
        B: Serialize + DynamicType,
    {
        zbus::block_on(async {
            let call = self
                .0
                .call_method(Some(service), path, Some(interface), method, body);
            zruntime::SharedRuntime::current()
                .ok()?
                .timeout(timeout, call)
                .await
                .ok()?
                .ok()
        })
    }

    /// Calls a method and reads its reply as `R`.
    pub fn call_for<B, R>(
        &self,
        service: &str,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
        timeout: Duration,
    ) -> Option<R>
    where
        B: Serialize + DynamicType,
        R: for<'d> DynamicDeserialize<'d>,
    {
        self.call(service, path, interface, method, body, timeout)?
            .body()
            .deserialize()
            .ok()
    }
}
