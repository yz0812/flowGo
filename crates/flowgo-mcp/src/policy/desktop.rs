//! Workers wait for the desktop, never the reverse. Do not hold the policy
//! mutex across a UI callback, approval, or save (which can republish titles).
use super::*;
use crate::Output;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) type Handler = Arc<dyn Fn(DesktopRequest) + Send + Sync>;

pub enum DesktopReply {
    Done(Value),
    Review(Vec<String>),
}

pub struct DesktopRequest {
    registry: Registry,
    key: (Client, String),
    ticket: Ticket,
    tool: String,
    args: Value,
    approved: Option<Vec<String>>,
    response: mpsc::SyncSender<Result<DesktopReply>>,
}

impl DesktopRequest {
    pub fn tool(&self) -> &str {
        &self.tool
    }
    pub fn args(&self) -> &Value {
        &self.args
    }
    pub fn client(&self) -> Client {
        self.key.0
    }
    pub fn current(&self) -> bool {
        self.ticket.current()
    }
    pub fn approval(&self) -> Option<&[String]> {
        self.approved.as_deref()
    }

    /// Linearization point for a write. An earlier cancellation, revocation,
    /// deadline or request-id reuse must invalidate even a queued UI message.
    pub fn claim_commit(&self) -> Result<()> {
        let mut s = self.registry.lock();
        let account = s.accounts.get(&self.key.0).ok_or("UNAUTHORIZED")?;
        account.grant.permits(self.tool(), false)?;
        let task = s.running.get_mut(&self.key).ok_or("CANCELLED")?;
        if !self.current()
            || task.committing
            || task.tool != self.tool
            || self.args["dry_run"] != false
        {
            return Err("CANCELLED");
        }
        task.committing = true;
        Ok(())
    }

    pub fn reply(self, result: Result<DesktopReply>) {
        let _ = self.response.try_send(result);
    }
}

impl Client {
    /// The random client UUID changes on rotation. Never expose an internal
    /// target ID, which can itself contain a path or launch metadata.
    pub fn app_id(self, target: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(self.0.as_bytes());
        hash.update(target.as_bytes());
        format!("{:x}", hash.finalize())
    }
}

impl Registry {
    pub fn on_desktop(&self, dispatch: impl Fn(DesktopRequest) + Send + Sync + 'static) {
        self.lock().desktop = Some(Arc::new(dispatch));
    }
}

impl Call {
    pub(crate) fn manage(&self, args: &Value) -> Result<Output> {
        let send = self
            .registry
            .lock()
            .desktop
            .clone()
            .ok_or("DESKTOP_UNAVAILABLE")?;
        let mut approved = None;
        loop {
            self.status()?;
            let (response, rx) = mpsc::sync_channel(1);
            send(DesktopRequest {
                registry: self.registry.clone(),
                key: self.key.clone(),
                ticket: self.ticket.clone(),
                tool: self.tool.clone(),
                args: args.clone(),
                approved: approved.clone(),
                response,
            });
            let reply = loop {
                match rx.recv_timeout(Duration::from_millis(40)) {
                    Ok(result) => break result?,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Err("BUSY"),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if !self
                            .registry
                            .lock()
                            .running
                            .get(&self.key)
                            .is_some_and(|t| t.committing)
                        {
                            self.status()?;
                        }
                    }
                }
            };
            match reply {
                DesktopReply::Done(data) => return Ok(data.into()),
                DesktopReply::Review(changes) if approved.is_none() && !changes.is_empty() => {
                    self.review(&self.tool, changes.clone())?;
                    approved = Some(changes);
                }
                DesktopReply::Review(_) => return Err("VERSION_CONFLICT"),
            }
        }
    }
}
