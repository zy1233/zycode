//! The phone: one session of a paired computer on the screen (Phase 4, step M4.4). The app gives
//! the key store of the system ([`crate::KeyVault`]) and the way to ask the owner of the phone
//! ([`Owner`]). Everything here also works without a phone, so the tests run with a real daemon.

mod parts;
mod rehearsal;
mod timeline;

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use thiserror::Error;
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout};
use zycode_protocol::{
    ApprovalRespondRequest, AttachRequest, CreateSessionRequest, EventEnvelope, LoadSessionRequest,
    PersistedSessionSummary, SessionMeta, SessionStatus, SteerRequest, error_codes,
};
use zycode_remote::PairingLink;

pub use timeline::{Approval, Change, Choice, Link, Row, RowKind, Status, Tool};

use crate::{
    ClientError, ClientSessionProjection, Computer, RemoteError, RemoteStore, ZycodeClient,
};
use timeline::Timeline;

/// The shortest time between two changes of the screen. The model can write 60 times a second; to
/// read, 25 changes are enough, and the phone has time for the finger that scrolls.
const FRAME: Duration = Duration::from_millis(40);
/// How long a connection has to answer when the user looks at the app again. Then a new one is made:
/// the state must be there after 3 seconds (S5).
const ANSWER: Duration = Duration::from_secs(1);
/// The time before the next try, when the computer is not there. It doubles.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LAST_PAUSE: Duration = Duration::from_secs(30);

/// Why the owner of the phone did not confirm.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotConfirmed {
    #[error("you did not confirm")]
    Cancelled,
    /// Then who holds the phone is nobody that it knows.
    #[error("this phone has no screen lock, so it cannot check who you are")]
    NoScreenLock,
    #[error("this phone could not ask who you are: {0}")]
    Failed(String),
}

pub type Asking = Pin<Box<dyn Future<Output = Result<(), NotConfirmed>> + Send>>;

/// The system of the phone asks who holds it: the finger, the face, or the code of the screen lock.
pub trait Owner: fmt::Debug + Send + Sync {
    fn confirm(&self, title: &str, text: &str) -> Asking;
}

#[derive(Debug, Error)]
pub enum AnswerError {
    #[error(transparent)]
    NotConfirmed(#[from] NotConfirmed),
    /// The question is not there any more, or it does not have this answer.
    #[error("the agent does not wait for this answer any more")]
    Gone,
    #[error(transparent)]
    Client(#[from] ClientError),
}

/// The computers of this phone.
#[derive(Debug, Clone)]
pub struct Phone {
    keys: Arc<Keys>,
    /// The ones that were used, with their connections: a list and a session share one.
    used: Arc<Mutex<HashMap<String, Arc<RemoteComputer>>>>,
}

#[derive(Debug)]
struct Keys {
    store: RemoteStore,
    owner: Arc<dyn Owner>,
    /// What the computers show.
    name: String,
}

impl Phone {
    pub fn new(store: RemoteStore, owner: Arc<dyn Owner>, name: &str) -> Self {
        let name = name.to_owned();
        Self {
            keys: Arc::new(Keys { store, owner, name }),
            used: Arc::default(),
        }
    }

    pub fn computers(&self) -> Result<Vec<Computer>, RemoteError> {
        self.keys.store.computers()
    }

    pub fn forget(&self, computer: &str) -> Result<bool, RemoteError> {
        self.used().remove(computer);
        self.keys.store.forget(computer)
    }

    /// The link must be checked by the user before: any page can open one. See [`PairingLink`] for
    /// the name of the computer in it.
    pub async fn pair(&self, link: &str) -> Result<Computer, RemoteError> {
        let paired = self.keys.store.pair(link, &self.keys.name).await?;
        self.used().remove(&paired.name);
        Ok(paired)
    }

    /// The test of a long answer on this phone (S2 of the plan): a model writes 60 times a second,
    /// until there are 2,000 lines. It needs no computer, and goes the way of a real session.
    pub fn rehearse(&self) -> Watch {
        self.computer("").show("rehearsal", rehearsal::write)
    }

    pub fn computer(&self, name: &str) -> Arc<RemoteComputer> {
        let mut used = self.used();
        let computer = used.entry(name.to_owned()).or_insert_with(|| {
            Arc::new(RemoteComputer {
                keys: Arc::clone(&self.keys),
                name: name.to_owned(),
                line: AsyncMutex::default(),
                dead: watch::Sender::new(0),
            })
        });
        Arc::clone(computer)
    }

    fn used(&self) -> MutexGuard<'_, HashMap<String, Arc<RemoteComputer>>> {
        self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The name of the computer in a pairing link, to ask the user before the pairing.
pub fn computer_of(link: &str) -> Result<String, RemoteError> {
    Ok(PairingLink::parse(link)?.computer)
}

/// A session in the list of a computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub id: String,
    /// What the user wrote first. Empty for a new session.
    pub title: String,
    pub cwd: String,
    /// The agent works, or waits for an answer.
    pub busy: bool,
}

fn listed(open: &[SessionMeta], saved: Vec<PersistedSessionSummary>) -> Vec<Listed> {
    let new = |meta: &&SessionMeta| !saved.iter().any(|s| s.session_id == meta.session_id);
    let mut all: Vec<Listed> = open
        .iter()
        .filter(new)
        .map(|meta| Listed {
            id: meta.session_id.clone(),
            title: String::new(),
            cwd: meta.cwd.clone(),
            busy: false,
        })
        .collect();
    all.extend(saved.into_iter().map(|saved| Listed {
        id: saved.session_id,
        title: saved.title,
        cwd: saved.cwd,
        busy: false,
    }));
    for session in &mut all {
        let mut open = open.iter().filter(|meta| meta.session_id == session.id);
        session.busy = open.any(|meta| meta.status != SessionStatus::Idle);
    }
    all.sort_by_key(|session| !session.busy);
    all
}

/// The connection to one paired computer. It is made when something needs it.
#[derive(Debug)]
pub struct RemoteComputer {
    keys: Arc<Keys>,
    name: String,
    line: AsyncMutex<Option<Line>>,
    /// It counts the connections that stopped to bring answers.
    dead: watch::Sender<u64>,
}

struct Line(Arc<ZycodeClient>);

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Line")
    }
}

impl RemoteComputer {
    async fn client(&self) -> Result<Arc<ZycodeClient>, RemoteError> {
        let mut line = self.line.lock().await;
        if let Some(Line(client)) = &*line
            && !client.is_closed().await
        {
            return Ok(Arc::clone(client));
        }
        *line = None;
        let made = self.keys.store.connect(&self.name, &self.keys.name).await?;
        let client = Arc::new(made);
        *line = Some(Line(Arc::clone(&client)));
        Ok(client)
    }

    /// `true`: `client` is the connection, and it brings answers. If it does not, the next one that
    /// needs a connection makes a new one.
    async fn answers(&self, client: &Arc<ZycodeClient>) -> bool {
        if matches!(timeout(ANSWER, client.status()).await, Ok(Ok(_))) {
            return true;
        }
        let mut line = self.line.lock().await;
        if line
            .as_ref()
            .is_some_and(|Line(now)| Arc::ptr_eq(now, client))
        {
            *line = None;
            // The screen of a session must not go on to listen to it.
            self.dead.send_modify(|count| *count += 1);
        }
        false
    }

    /// Run `call` on a connection that works. The app can have been in the background before it.
    async fn call<T, F>(&self, call: impl FnOnce(Arc<ZycodeClient>) -> F) -> Result<T, ClientError>
    where
        F: Future<Output = Result<T, ClientError>>,
    {
        let mut client = self.client().await?;
        if !self.answers(&client).await {
            client = self.client().await?;
        }
        call(client).await
    }

    /// The sessions of the computer: the ones where the agent works, then the others, the last used
    /// first.
    pub async fn sessions(&self) -> Result<Vec<Listed>, ClientError> {
        self.call(async |client| {
            let open = client.list_sessions().await?;
            let saved = client.list_session_history(None, Some(50)).await?;
            Ok(listed(&open, saved))
        })
        .await
    }

    /// Open a new session in a folder of the computer.
    pub async fn start(&self, cwd: &str) -> Result<String, ClientError> {
        let request = CreateSessionRequest {
            cwd: cwd.to_owned(),
            ..CreateSessionRequest::default()
        };
        let made = self.call(async |client| client.create_session(request).await);
        Ok(made.await?.session_id)
    }

    /// Show a session. Drop the [`Watch`] to end it.
    pub fn watch(self: &Arc<Self>, session_id: &str) -> Watch {
        let (computer, session) = (Arc::clone(self), session_id.to_owned());
        self.show(session_id, |shared| follow(computer, session, shared))
    }

    fn show<F>(self: &Arc<Self>, session_id: &str, work: impl FnOnce(Arc<Shared>) -> F) -> Watch
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let shared = Arc::new(Shared {
            state: Mutex::new((ClientSessionProjection::empty(), Link::default())),
            version: watch::Sender::new(0),
            wake: Notify::new(),
            closed: watch::Sender::new(false),
        });
        let (work, screen) = (work(Arc::clone(&shared)), Arc::clone(&shared));
        let (computer, id) = (Arc::clone(self), session_id.to_owned());
        tokio::spawn(async move {
            tokio::select! {
                () = work => {}
                () = screen.closed() => computer.leave(&id).await,
            }
        });
        let mut news = shared.version.subscribe();
        news.mark_changed();
        Watch {
            computer: Arc::clone(self),
            session_id: session_id.to_owned(),
            screen: AsyncMutex::new(Shown {
                timeline: Timeline::default(),
                news,
                next: Instant::now(),
            }),
            shared,
        }
    }

    /// The events of a session that nobody looks at would still come, and cost.
    async fn leave(&self, session_id: &str) {
        let line = self.line.lock().await;
        if let Some(Line(client)) = &*line {
            let _ = timeout(ANSWER, client.detach(session_id)).await;
        }
    }
}

/// What [`follow`] knows.
#[derive(Debug)]
struct Shared {
    state: Mutex<(ClientSessionProjection, Link)>,
    /// It counts the changes of the state.
    version: watch::Sender<u64>,
    /// The user looks at the app again.
    wake: Notify,
    /// The screen of the session is gone.
    closed: watch::Sender<bool>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, (ClientSessionProjection, Link)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<T>(&self, change: impl FnOnce(&mut ClientSessionProjection, &mut Link) -> T) -> T {
        let result = {
            let (session, link) = &mut *self.state();
            change(session, link)
        };
        self.version.send_modify(|version| *version += 1);
        result
    }

    async fn closed(&self) {
        let _ = self.closed.subscribe().wait_for(|closed| *closed).await;
    }

    fn set(&self, link: Link) {
        self.change(|_, now| *now = link);
    }
}

/// Keep the state of the session equal to the one of the computer, for as long as the screen shows
/// it.
async fn follow(computer: Arc<RemoteComputer>, session_id: String, shared: Arc<Shared>) {
    let mut pause = FIRST_PAUSE;
    let mut dead = computer.dead.subscribe();
    loop {
        dead.mark_unchanged();
        let error = match attach(&computer, &session_id, &shared).await {
            Ok((client, events)) => {
                shared.set(Link::Online);
                let began = Instant::now();
                take(&computer, &client, events, &mut dead, &shared).await;
                // A connection that ends at once is not one that works.
                if began.elapsed() > FIRST_PAUSE {
                    pause = FIRST_PAUSE;
                    shared.set(Link::Connecting);
                    continue;
                }
                RemoteError::Client(ClientError::Closed)
            }
            Err(error) => error,
        };
        let retry = error.can_pass();
        let why = error.to_string();
        shared.set(Link::Offline { why, retry });
        tokio::select! {
            () = shared.wake.notified() => pause = FIRST_PAUSE,
            () = sleep(pause), if retry => pause = LAST_PAUSE.min(pause * 2),
        }
        shared.set(Link::Connecting);
    }
}

/// Take the events until some are missing, or the connection does not work any more.
async fn take(
    computer: &RemoteComputer,
    client: &Arc<ZycodeClient>,
    mut events: mpsc::Receiver<EventEnvelope>,
    dead: &mut watch::Receiver<u64>,
    shared: &Shared,
) {
    loop {
        tokio::select! {
            _ = dead.changed() => return,
            event = events.recv() => {
                let Some(event) = event else { return };
                if shared.change(|session, _| session.apply_event(&event)).is_err() {
                    return;
                }
            }
            () = shared.wake.notified() => {
                if !computer.answers(client).await {
                    return;
                }
            }
        }
    }
}

type Events = (Arc<ZycodeClient>, mpsc::Receiver<EventEnvelope>);

async fn attach(
    computer: &RemoteComputer,
    session_id: &str,
    shared: &Shared,
) -> Result<Events, RemoteError> {
    let client = computer.client().await?;
    let mut request = AttachRequest {
        session_id: session_id.to_owned(),
        last_epoch: None,
        after_seq: None,
    };
    {
        let (session, _) = &*shared.state();
        if session.session_meta.is_some() {
            request.last_epoch = Some(session.daemon_epoch.clone());
            request.after_seq = Some(session.last_seq);
        }
    }
    let mut attached = client.attach(request.clone()).await;
    let closed = |e: &ClientError| matches!(e, ClientError::Rpc(e) if e.code == error_codes::SESSION_NOT_FOUND);
    // The daemon started again, or it closed the session: then there is still its file. Without
    // one, the user deleted the session, and `load_session` would make a new one with this id.
    if attached.as_ref().is_err_and(closed) && has_file(&client, session_id).await? {
        let load = LoadSessionRequest {
            session_id: session_id.to_owned(),
            cwd: None,
            permission_mode: None,
            engine: None,
        };
        client.load_session(load).await?;
        attached = client.attach(request.clone()).await;
    }
    let (state, events) = attached?;
    if shared
        .change(|session, _| session.apply_attach(&state))
        .is_err()
    {
        // The events do not go on from what is here: take the whole state.
        (request.last_epoch, request.after_seq) = (None, None);
        let (state, events) = client.attach(request).await?;
        let _ = shared.change(|session, _| session.apply_attach(&state));
        return Ok((client, events));
    }
    Ok((client, events))
}

async fn has_file(client: &ZycodeClient, session_id: &str) -> Result<bool, ClientError> {
    // The most that the daemon lists. The last ones come first, and this session is a new one.
    let saved = client.list_session_history(None, Some(200)).await?;
    Ok(saved.iter().any(|saved| saved.session_id == session_id))
}

/// A session on the screen.
#[derive(Debug)]
pub struct Watch {
    computer: Arc<RemoteComputer>,
    session_id: String,
    shared: Arc<Shared>,
    screen: AsyncMutex<Shown>,
}

#[derive(Debug)]
struct Shown {
    timeline: Timeline,
    news: watch::Receiver<u64>,
    /// When the screen can change again.
    next: Instant,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.close();
    }
}

impl Watch {
    /// Wait for the next change of the screen. The app asks again when it has drawn this one, so a
    /// slow phone gets fewer and larger changes, and nothing waits in a queue. None: the watch is
    /// closed.
    pub async fn next(&self) -> Option<Change> {
        tokio::select! {
            biased;
            () = self.shared.closed() => None,
            change = self.change() => Some(change),
        }
    }

    async fn change(&self) -> Change {
        let mut shown = self.screen.lock().await;
        loop {
            // The sender is in `self.shared`, so it is there.
            let _ = shown.news.changed().await;
            sleep_until(shown.next).await;
            shown.news.mark_unchanged();
            let change = {
                let (session, link) = &*self.shared.state();
                shown.timeline.change(session, link)
            };
            if let Some(change) = change {
                shown.next = Instant::now() + FRAME;
                return change;
            }
        }
    }

    /// Stop to follow the session, and end [`Watch::next`].
    pub fn close(&self) {
        self.shared.closed.send_replace(true);
    }

    /// The user looks at the app again: make sure that the connection works, now.
    pub fn wake(&self) {
        self.shared.wake.notify_one();
    }

    /// Send what the user wrote: a new turn, or a word to the one that runs. It returns when the
    /// computer has it. After an error, the user can send the text again.
    pub async fn send(&self, text: &str) -> Result<(), ClientError> {
        let session_id = self.session_id.clone();
        if self.busy() {
            let request = SteerRequest {
                session_id: session_id.clone(),
                steer_id: uuid::Uuid::now_v7().to_string(),
                text: text.to_owned(),
                attachments: Vec::new(),
            };
            let taken = self
                .computer
                .call(async |client| client.steer(request).await);
            if taken.await?.queued {
                return Ok(());
            }
            // The turn ended meanwhile.
        }
        let mut news = self.shared.version.subscribe();
        let text = text.to_owned();
        let turn = self.computer.call(async move |client| {
            // The call ends with the turn. It goes on when this method has returned.
            let turn = async move { client.prompt(&session_id, &text).await };
            Ok(tokio::spawn(turn))
        });
        let mut turn = turn.await?;
        loop {
            tokio::select! {
                ended = &mut turn => {
                    return match ended {
                        Ok(result) => result.map(drop),
                        Err(_) => Err(ClientError::Interrupted),
                    };
                }
                _ = news.changed() => if self.busy() {
                    return Ok(());
                }
            }
        }
    }

    fn busy(&self) -> bool {
        let (session, _) = &*self.shared.state();
        let meta = session.session_meta.as_ref();
        meta.is_some_and(|meta| meta.status != SessionStatus::Idle)
    }

    /// End the turn.
    pub async fn stop(&self) -> Result<(), ClientError> {
        self.computer
            .call(async |client| client.cancel(&self.session_id).await)
            .await
    }

    /// Answer an approval, after the owner of the phone confirmed (threat T5). There is no other
    /// way to answer from a phone. `title` is in the language of the user; the text below it comes
    /// from the question of the daemon. `false`: somebody else answered before.
    pub async fn answer(
        &self,
        request_id: &str,
        option: &str,
        title: &str,
    ) -> Result<bool, AnswerError> {
        let text = {
            let (session, _) = &*self.shared.state();
            let asked = session.pending_approvals.get(request_id);
            let asked = timeline::approval(asked.ok_or(AnswerError::Gone)?);
            let mut options = asked.options.iter();
            let chosen = options.find(|choice| choice.id == option);
            let chosen = chosen.ok_or(AnswerError::Gone)?;
            format!("{}\n{}: {}", chosen.name, asked.tool, asked.summary)
        };
        self.computer.keys.owner.confirm(title, &text).await?;
        let request = ApprovalRespondRequest {
            session_id: self.session_id.clone(),
            request_id: request_id.to_owned(),
            decision: option.to_owned(),
        };
        let answer = self
            .computer
            .call(async |client| client.respond_approval(request).await);
        Ok(answer.await?.claimed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sessions_where_the_agent_works_come_first() {
        let open = |id: &str, status| SessionMeta {
            session_id: id.to_owned(),
            status,
            ..SessionMeta::default()
        };
        let open = [
            open("new", SessionStatus::Idle),
            open("old", SessionStatus::Busy),
            open("last", SessionStatus::Idle),
        ];
        let saved = ["last", "middle", "old"].map(|id| PersistedSessionSummary {
            session_id: id.to_owned(),
            title: format!("The {id} one"),
            cwd: "/home".to_owned(),
            created_at: String::new(),
            updated_at_ms: 0,
        });
        let listed = listed(&open, saved.to_vec());
        let shown: Vec<_> = listed.iter().map(|s| (&*s.id, &*s.title, s.busy)).collect();
        assert_eq!(
            shown,
            [
                ("old", "The old one", true),
                ("new", "", false),
                ("last", "The last one", false),
                ("middle", "The middle one", false),
            ]
        );
    }
}
