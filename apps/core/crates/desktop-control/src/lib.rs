//! A private, bounded channel. There is no listening socket or ambient window lookup.
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

pub enum Action {
    PresentPdf(Box<skaf_pdf_engine::PreparedDocument>),
    PresentDocs(Box<skaf_docs_engine::doc::Document>),
    Status,
    GoTo(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    pub kind: &'static str,
    pub page: usize,
    pub pages: usize,
    pub dirty: bool,
}

pub type Response = Result<Status, String>;
pub type Receiver = async_channel::Receiver<Request>;

pub struct Request {
    action: Action,
    expires: Instant,
    reply: mpsc::SyncSender<Response>,
}

enum Dispatch {
    Expired,
    Ready { action: Action, reply: mpsc::SyncSender<Response> },
}

impl Request {
    fn dispatch(self, now: Instant) -> Dispatch {
        if now < self.expires { Dispatch::Ready { action: self.action, reply: self.reply } } else { Dispatch::Expired }
    }

    pub fn handle(self, run: impl FnOnce(Action) -> Response) {
        if let Dispatch::Ready { action, reply } = self.dispatch(Instant::now()) {
            let _ = reply.try_send(run(action));
        }
    }
}

pub struct Client(async_channel::Sender<Request>);

pub fn channel() -> (Client, Receiver) {
    let (send, receive) = async_channel::bounded(1);
    (Client(send), receive)
}

impl Client {
    /// Called only from the stdio worker. A closed window cancels queued work.
    pub fn call(&self, action: Action) -> Response {
        const LIMIT: Duration = Duration::from_secs(15);
        let (reply, result) = mpsc::sync_channel(1);
        self.0.try_send(Request { action, expires: Instant::now() + LIMIT, reply }).map_err(|_| "The desktop window is busy or closed.")?;
        result.recv_timeout(LIMIT).map_err(|_| "The desktop window did not respond.")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_expires_requests_and_closes_with_its_window() {
        let (client, window) = channel();
        let (reply, result) = mpsc::sync_channel(1);
        Request { action: Action::GoTo(2), expires: Instant::now(), reply }.handle(|_| panic!("expired action"));
        assert!(result.try_recv().is_err());
        drop(window);
        assert!(client.call(Action::Status).is_err());
    }
}
