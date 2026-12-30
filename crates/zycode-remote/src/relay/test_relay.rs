//! A relay in the memory of a test. It keeps the rules of the real one (`relay/`, a Cloudflare
//! Worker): the tests in
//! `zycode-daemon/tests/relay.rs` run with both, so that the two cannot drift apart.
//!
//! It has more than the real one: a test can see what passed through it, and break it.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinSet};
use tokio_tungstenite::accept_hdr_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{StatusCode, header};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};

use super::{
    ACK, DATA, DESK_OFFLINE, DEVICE_GONE, DeskToken, DeviceToken, MAX_MESSAGE, OPEN, REASON_HEADER,
    REPLACED, ROOM_FULL, RelayUrl, RoomId, WINDOW,
};

/// The most devices in a room at the same time.
pub const MAX_DEVICES: usize = 16;
/// Messages that a connection may send at once, and then each second.
pub const BURST: u32 = 4000;
const PER_SECOND: u32 = 400;
/// The time for the other side to answer a close.
const CLOSE_TIME: Duration = Duration::from_secs(5);

/// A relay on a port of this computer. It ends when it is dropped.
pub struct TestRelay {
    address: SocketAddr,
    state: Arc<Mutex<State>>,
    listener: AbortHandle,
}

#[derive(Default)]
struct State {
    rooms: HashMap<RoomId, Room>,
    next_id: u64,
    connections: JoinSet<()>,
    down: bool,
    seen: Vec<u8>,
    messages: usize,
}

type Out = mpsc::UnboundedSender<Message>;

#[derive(Default)]
struct Room {
    line: Option<(u64, Out)>,
    devices: HashMap<String, Pair>,
}

/// A device, and the connection of the desk for it when the desk has made one.
struct Pair {
    device: Out,
    desk: Option<Out>,
    /// Bytes that the device sent and the desk did not take yet, and the other way.
    from_device: usize,
    from_desk: usize,
}

/// Who a connection is.
#[derive(Clone)]
enum Role {
    Line { room: RoomId },
    Desk { room: RoomId, device: String },
    Device { room: RoomId, id: String },
}

impl TestRelay {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("its address");
        let state = Arc::<Mutex<State>>::default();
        let shared = Arc::clone(&state);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut state = lock(&shared);
                if !state.down {
                    let _ = stream.set_nodelay(true);
                    state.connections.spawn(serve(stream, Arc::clone(&shared)));
                }
            }
        });
        Self {
            address,
            state,
            listener: task.abort_handle(),
        }
    }

    pub fn url(&self) -> RelayUrl {
        RelayUrl::parse(&format!("ws://{}", self.address)).expect("a relay on this computer")
    }

    /// `true`: end all connections and take no new ones, as a relay that does not run.
    pub fn set_down(&self, down: bool) {
        let mut state = lock(&self.state);
        state.down = down;
        if down {
            state.connections.abort_all();
            state.rooms.clear();
        }
    }

    /// End all connections and forget everything, as a new version of the relay does.
    pub fn restart(&self) {
        self.set_down(true);
        self.set_down(false);
    }

    /// Everything that the relay could read: the requests with their headers, and what was in the
    /// messages.
    pub fn seen(&self) -> Vec<u8> {
        lock(&self.state).seen.clone()
    }

    /// How many messages came in on the connections of devices and of the desk for them.
    pub fn messages(&self) -> usize {
        lock(&self.state).messages
    }

    /// How many devices have a connection to the desk now.
    pub fn devices(&self) -> usize {
        self.count(true)
    }

    /// How many devices wait for the desk now.
    pub fn waiting(&self) -> usize {
        self.count(false)
    }

    fn count(&self, connected: bool) -> usize {
        let state = lock(&self.state);
        let pairs = state.rooms.values().flat_map(|room| room.devices.values());
        pairs
            .filter(|pair| pair.desk.is_some() == connected)
            .count()
    }
}

impl Drop for TestRelay {
    fn drop(&mut self) {
        self.listener.abort();
        self.set_down(true);
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How many messages a connection may send now.
struct Budget {
    left: f64,
    counted: Instant,
}

impl Budget {
    fn new() -> Self {
        Self {
            left: f64::from(BURST),
            counted: Instant::now(),
        }
    }

    fn spend(&mut self) -> bool {
        let earned = self.counted.elapsed().as_secs_f64() * f64::from(PER_SECOND);
        self.left = (self.left + earned).min(f64::from(BURST)) - 1.0;
        self.counted = Instant::now();
        self.left >= 0.0
    }
}

fn close(out: &Out, code: u16) {
    let code = CloseCode::from(code);
    let reason = "".into();
    let _ = out.send(Message::Close(Some(CloseFrame { code, reason })));
}

impl State {
    fn admit(&mut self, request: &Request) -> Result<Role, (StatusCode, &'static str)> {
        self.seen
            .extend(format!("{} {:?}\n", request.uri(), request.headers()).bytes());
        let bearer = request.headers().get(header::AUTHORIZATION);
        let bearer = bearer.and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "));
        let bearer = bearer.ok_or((StatusCode::UNAUTHORIZED, "no-token"))?;
        let no_token = |_| (StatusCode::UNAUTHORIZED, "no-token");
        let path = request.uri().path();
        if path == "/v1/device" {
            let room = DeviceToken::parse(bearer).map_err(no_token)?.room();
            let found = self.rooms.get(&room).filter(|room| room.line.is_some());
            let found = found.ok_or((StatusCode::SERVICE_UNAVAILABLE, DESK_OFFLINE))?;
            if found.devices.len() >= MAX_DEVICES {
                return Err((StatusCode::TOO_MANY_REQUESTS, ROOM_FULL));
            }
            self.next_id += 1;
            let id = format!("d{}", self.next_id);
            return Ok(Role::Device { room, id });
        }
        let room = DeskToken::parse(bearer).map_err(no_token)?.room();
        if path == "/v1/desk" {
            return Ok(Role::Line { room });
        }
        let Some(device) = path.strip_prefix("/v1/desk/") else {
            return Err((StatusCode::NOT_FOUND, "no-such-page"));
        };
        let waits = self.pair(&room, device).is_some_and(|p| p.desk.is_none());
        if !waits {
            return Err((StatusCode::NOT_FOUND, DEVICE_GONE));
        }
        let device = device.to_owned();
        Ok(Role::Desk { room, device })
    }

    fn pair(&mut self, room: &RoomId, device: &str) -> Option<&mut Pair> {
        self.rooms.get_mut(room)?.devices.get_mut(device)
    }

    /// The WebSocket of `role` is open. `number` tells the connections apart.
    fn join(&mut self, role: &Role, out: &Out, number: u64) {
        match role {
            Role::Line { room } => {
                let room = self.rooms.entry(*room).or_default();
                if let Some((_, old)) = room.line.replace((number, out.clone())) {
                    close(&old, REPLACED);
                }
                for (id, _) in room.devices.iter().filter(|(_, pair)| pair.desk.is_none()) {
                    let _ = out.send(Message::text(format!("device {id}")));
                }
            }
            Role::Device { room, id } => {
                let room = self.rooms.entry(*room).or_default();
                let pair = Pair {
                    device: out.clone(),
                    desk: None,
                    from_device: 0,
                    from_desk: 0,
                };
                room.devices.insert(id.clone(), pair);
                if let Some((_, line)) = &room.line {
                    let _ = line.send(Message::text(format!("device {id}")));
                }
            }
            Role::Desk { room, device } => match self.pair(room, device) {
                Some(pair) if pair.desk.is_none() => {
                    pair.desk = Some(out.clone());
                    let _ = pair.device.send(Message::text(OPEN));
                }
                _ => close(out, 1001),
            },
        }
    }

    /// Pass a message on. `Err`: the sender does not keep the rules, with the code to close with.
    fn pass(&mut self, role: &Role, message: &Message) -> Result<(), u16> {
        self.seen.extend(message.clone().into_data());
        let (room, device, from_device) = match role {
            // Nothing that the desk says here has a meaning yet.
            Role::Line { .. } => return Ok(()),
            Role::Desk { room, device } => (room, device, false),
            Role::Device { room, id } => (room, id, true),
        };
        self.messages += 1;
        let Message::Binary(bytes) = message else {
            return Err(1003);
        };
        let pair = self.pair(room, device).ok_or(1001u16)?;
        let Some(desk) = &pair.desk else {
            return Err(1008);
        };
        let (to, mine, others) = if from_device {
            (desk, &mut pair.from_device, &mut pair.from_desk)
        } else {
            (&pair.device, &mut pair.from_desk, &mut pair.from_device)
        };
        match bytes.first() {
            Some(&DATA) => {
                *mine += bytes.len() - 1;
                if *mine > WINDOW {
                    return Err(1008);
                }
            }
            Some(&ACK) => {
                let taken = bytes[1..].try_into().map(u32::from_be_bytes);
                let taken = taken.map_err(|_| 1008u16)? as usize;
                *others = others.checked_sub(taken).ok_or(1008u16)?;
            }
            _ => return Err(1008),
        }
        let _ = to.send(message.clone());
        Ok(())
    }

    fn leave(&mut self, role: &Role, number: u64) {
        let (room, device) = match role {
            Role::Line { room } => {
                let room = self.rooms.get_mut(room);
                if let Some(room) = room.filter(|r| r.line.as_ref().is_some_and(|l| l.0 == number))
                {
                    room.line = None;
                }
                return;
            }
            Role::Desk { room, device } => (room, device),
            Role::Device { room, id } => (room, id),
        };
        let room = self.rooms.get_mut(room);
        if let Some(pair) = room.and_then(|room| room.devices.remove(device)) {
            close(&pair.device, 1000);
            if let Some(desk) = &pair.desk {
                close(desk, 1000);
            }
        }
    }
}

async fn serve(stream: TcpStream, state: Arc<Mutex<State>>) {
    let mut role = None;
    #[expect(
        clippy::result_large_err,
        reason = "the type is the one of tungstenite"
    )]
    let admit = |request: &Request, response: Response| match lock(&state).admit(request) {
        Ok(admitted) => {
            role = Some(admitted);
            Ok(response)
        }
        Err((status, reason)) => {
            let mut refusal = ErrorResponse::new(None);
            *refusal.status_mut() = status;
            let reason = reason.parse().expect("a plain word");
            refusal.headers_mut().insert(REASON_HEADER, reason);
            Err(refusal)
        }
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let socket = accept_hdr_async_with_config(stream, admit, Some(config)).await;
    let (Ok(socket), Some(role)) = (socket, role) else {
        return;
    };
    let (mut sink, mut messages) = socket.split();
    let (out, mut queue) = mpsc::unbounded_channel();
    let number = {
        let mut state = lock(&state);
        state.next_id += 1;
        let number = state.next_id;
        state.join(&role, &out, number);
        number
    };
    let write = async move {
        while let Some(message) = queue.recv().await {
            let last = message.is_close();
            if sink.send(message).await.is_err() || last {
                return;
            }
        }
    };
    let read = async {
        let mut budget = Budget::new();
        while let Some(Ok(message)) = messages.next().await {
            match message {
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) => {}
                message => {
                    let passed = if budget.spend() {
                        lock(&state).pass(&role, &message)
                    } else {
                        Err(1008)
                    };
                    if let Err(code) = passed {
                        close(&out, code);
                        // The writer ends this connection.
                        std::future::pending::<()>().await;
                    }
                }
            }
        }
    };
    tokio::select! {
        () = write => {}
        () = read => {}
    }
    lock(&state).leave(&role, number);
    // Take what the other side still sends, until it answers the close. To go away with unread
    // bytes resets the connection, and Windows then drops the close that this side sent.
    let rest = async { while let Some(Ok(_)) = messages.next().await {} };
    let _ = tokio::time::timeout(CLOSE_TIME, rest).await;
}
