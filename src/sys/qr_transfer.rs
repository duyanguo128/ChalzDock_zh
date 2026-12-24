//! On-demand, single-session QR Drop. Never log the bearer URL or request headers.
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::mem::size_of_val;
use std::net::{IpAddr, Ipv4Addr, Shutdown, TcpListener, TcpStream, UdpSocket};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, AsRawSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use qrcode::{Color, QrCode};
use windows::Win32::Foundation::{BOOLEAN, ERROR_INSUFFICIENT_BUFFER, HANDLE, WIN32_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetIpAddrTable, MIB_IPADDRROW_XP, MIB_IPADDRTABLE, MIB_IPADDR_DELETED, MIB_IPADDR_DISCONNECTED,
};
use windows::Win32::Storage::FileSystem::{
    FileDispositionInfo, FileRenameInfo, SetFileInformationByHandle, DELETE,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO,
    FILE_SHARE_READ,
};
use windows::Win32::System::IO::CancelIoEx;

use super::converter::{validate_local_output_dir, FileConverter};

pub const MAX_QR_SEND_FILES: usize = 12;
pub const QR_SESSION_TTL_SECS: u64 = 300;
pub const MAX_QR_UPLOAD_FILE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_QR_SESSION_UPLOAD_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_WORKERS: usize = 4;
const MAX_HEADER: usize = 16 * 1024;
const CHUNK: usize = 64 * 1024;
const TICK: Duration = Duration::from_millis(50);
const TIMEOUT: Duration = Duration::from_secs(15);
const SESSION_TTL: Duration = Duration::from_secs(QR_SESSION_TTL_SECS);
const NO_LAN: &str = "Connect PC & phone to the same Wi-Fi";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrMode {
    Send,
    Receive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    /// Row-major size * size booleans (true = dark module).
    pub modules: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrSendFile {
    pub path: PathBuf,
    pub name: String,
    pub size_bytes: u64,
    pub download_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrReceivedFile {
    pub path: PathBuf,
    pub name: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrSessionState {
    Idle,
    Active,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrSnapshot {
    pub mode: QrMode,
    pub state: QrSessionState,
    pub url: Option<String>,
    pub display_host: Option<String>,
    pub qr: Option<QrMatrix>,
    pub remaining_secs: u64,
    pub send_files: Vec<QrSendFile>,
    pub received_files: Vec<QrReceivedFile>,
    pub output_dir: PathBuf,
    pub active_transfer_name: Option<String>,
    pub active_transfer_bytes: u64,
    pub active_transfer_total: u64,
}

impl QrSnapshot {
    fn idle(mode: QrMode, output_dir: PathBuf) -> Self {
        Self {
            mode,
            state: QrSessionState::Idle,
            url: None,
            display_host: None,
            qr: None,
            remaining_secs: 0,
            send_files: Vec::new(),
            received_files: Vec::new(),
            output_dir,
            active_transfer_name: None,
            active_transfer_bytes: 0,
            active_transfer_total: 0,
        }
    }
}

struct Progress {
    name: String,
    bytes: u64,
    total: u64,
}

struct Client {
    socket: Arc<TcpStream>,
    progress: Option<Progress>,
}

// Only nonblocking accept and close touch this mutex. The server may drop
// the socket at its deadline even if another thread is updating the snapshot.
struct Listener {
    socket: Mutex<Option<TcpListener>>,
    stopped: AtomicBool,
    server: thread::Thread,
}

impl Listener {
    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn close(&self) {
        self.stopped.store(true, Ordering::Release);
        self.socket.lock().unwrap().take();
        self.server.unpark();
    }
}

// A single FIFO worker per Send session bounds staging concurrency and preserves
// the order of additions, including drops queued while the session is starting.
type StageJob = Box<dyn FnOnce(&Listener) -> Vec<QrSendFile> + Send>;

struct State {
    view: QrSnapshot,
    preferred_dir: PathBuf,
    epoch: u64,
    expires_at: Option<Instant>,
    listener: Option<Arc<Listener>>,
    additions: Option<mpsc::Sender<StageJob>>,
    clients: Vec<Client>,
    // Includes in-flight reservations so concurrent requests cannot exceed the limit.
    charged: u64,
}

impl State {
    fn live(&self, epoch: u64) -> bool {
        self.epoch == epoch && self.expires_at.is_some_and(|end| Instant::now() < end)
    }
}

struct Shared {
    state: Mutex<State>,
    active: AtomicBool,
    version: AtomicU64,
    workers: AtomicUsize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn changed(&self) {
        self.version.fetch_add(1, Ordering::Release);
    }

    // The listener is owned here, so stop closes the port even between accept ticks.
    fn end(&self, state: &mut State, status: QrSessionState) {
        state.epoch = state.epoch.wrapping_add(1);
        if let Some(listener) = state.listener.take() {
            listener.close();
        }
        state.additions = None;
        state.expires_at = None;
        for client in state.clients.drain(..) {
            let _ = client.socket.shutdown(Shutdown::Both);
            // Winsock shutdown prevents future reads, but an already pending
            // synchronous recv can otherwise sit until its 15-second timeout.
            // SAFETY: client owns this live socket for the duration of the call.
            unsafe {
                let _ = CancelIoEx(HANDLE(client.socket.as_raw_socket() as *mut _), None);
            }
        }
        state.charged = 0;
        state.view.state = status;
        state.view.url = None;
        state.view.display_host = None;
        state.view.qr = None;
        state.view.send_files.clear();
        self.active.store(false, Ordering::Release);
        self.changed();
    }
}

pub struct QrTransferService {
    shared: Arc<Shared>,
    servers: Mutex<Vec<JoinHandle<()>>>,
    default_dir: PathBuf,
}

impl QrTransferService {
    pub fn new() -> Self {
        let default_dir = FileConverter::default_output_dir();
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    view: QrSnapshot::idle(QrMode::Send, default_dir.clone()),
                    preferred_dir: default_dir.clone(),
                    epoch: 0,
                    expires_at: None,
                    listener: None,
                    additions: None,
                    clients: Vec::new(),
                    charged: 0,
                }),
                active: AtomicBool::new(false),
                version: AtomicU64::new(0),
                workers: AtomicUsize::new(0),
            }),
            servers: Mutex::new(Vec::new()),
            default_dir,
        }
    }

    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::Acquire)
    }

    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> QrSnapshot {
        let state = self.shared.lock();
        let mut snapshot = state.view.clone();
        if let Some(end) = state.expires_at {
            snapshot.remaining_secs = end
                .saturating_duration_since(Instant::now())
                .as_nanos()
                .div_ceil(1_000_000_000) as u64;
        }
        if let Some(p) = state.clients.iter().rev().find_map(|c| c.progress.as_ref()) {
            snapshot.active_transfer_name = Some(p.name.clone());
            snapshot.active_transfer_bytes = p.bytes;
            snapshot.active_transfer_total = p.total;
        }
        snapshot
    }

    pub fn start_send(&self, paths: Vec<PathBuf>) {
        self.start(QrMode::Send, paths, None, lan_ip, SESSION_TTL);
    }

    pub fn start_receive(&self, output_dir: Option<PathBuf>) {
        self.start(QrMode::Receive, Vec::new(), output_dir, lan_ip, SESSION_TTL);
    }

    pub fn stop(&self) {
        self.shared
            .end(&mut self.shared.lock(), QrSessionState::Idle);
    }

    #[allow(dead_code)]
    pub fn clear(&self) {
        let mut state = self.shared.lock();
        self.shared.end(&mut state, QrSessionState::Idle);
        state.view.received_files.clear();
        state.preferred_dir.clone_from(&self.default_dir);
        state.view.output_dir.clone_from(&self.default_dir);
    }

    pub fn shutdown(&self) {
        let deadline = Instant::now() + Duration::from_millis(120);
        self.stop();
        let mut servers = self.servers.lock().unwrap();
        // Never wait unboundedly for a filesystem operation or a stalled client.
        while Instant::now() < deadline {
            while let Some(i) = servers.iter().position(JoinHandle::is_finished) {
                let _ = servers.swap_remove(i).join();
            }
            if servers.is_empty() && self.shared.workers.load(Ordering::Acquire) == 0 {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Synchronous validation for worker callers. The UI can apply the result
    /// of its folder picker's validation with set_validated_output_dir.
    #[allow(dead_code)]
    pub fn set_output_dir(&self, dir: PathBuf) -> Result<PathBuf, String> {
        pin_dirs(&dir).map_err(|e| e.to_string())?;
        self.set_validated_output_dir(dir.clone());
        Ok(dir)
    }

    /// Only updates the selection. Start and every upload independently pin
    /// the chosen directory before using it, even if the picker validated it.
    pub fn set_validated_output_dir(&self, dir: PathBuf) {
        let mut state = self.shared.lock();
        state.preferred_dir.clone_from(&dir);
        state.view.output_dir = dir;
        self.shared.changed();
    }

    pub fn add_send_files(&self, paths: Vec<PathBuf>) {
        let tx = self.shared.lock().additions.clone();
        if let Some(tx) = tx {
            let _ = tx.send(Box::new(move |listener| {
                stage(paths, || !listener.stopped())
            }));
        }
    }

    pub fn clear_send_files(&self) {
        let mut state = self.shared.lock();
        if state.view.mode == QrMode::Send {
            self.shared.end(&mut state, QrSessionState::Idle);
        }
    }

    pub fn remove_send_file(&self, index: usize) {
        let mut state = self.shared.lock();
        if state.view.mode == QrMode::Send
            && state.view.state != QrSessionState::Active
            && state.additions.is_some()
        {
            // Invalidate any in-flight Send startup so a removed file can never be published.
            self.shared.end(&mut state, QrSessionState::Idle);
            return;
        }
        if index >= state.view.send_files.len() {
            return;
        }
        state.view.send_files.remove(index);
        if state.view.send_files.is_empty() && state.view.mode == QrMode::Send {
            self.shared.end(&mut state, QrSessionState::Idle);
        } else {
            self.shared.changed();
        }
    }
}

impl Drop for QrTransferService {
    fn drop(&mut self) {
        self.stop();
    }
}

impl QrTransferService {
    fn start(
        &self,
        mode: QrMode,
        paths: Vec<PathBuf>,
        dir: Option<PathBuf>,
        discover: fn() -> Option<Ipv4Addr>,
        ttl: Duration,
    ) {
        let (tx, rx) = mpsc::channel();
        let mut servers = self.servers.lock().unwrap();
        servers.retain(|server| !server.is_finished());
        let epoch = {
            let mut state = self.shared.lock();
            self.shared.end(&mut state, QrSessionState::Idle);
            state.view = QrSnapshot::idle(mode, dir.unwrap_or_else(|| state.preferred_dir.clone()));
            state.additions = (mode == QrMode::Send).then_some(tx);
            state.epoch
        };
        let shared = self.shared.clone();
        let spawn = thread::Builder::new()
            .name("qr-drop".into())
            .spawn(move || {
                let result = serve(&shared, epoch, mode, paths, discover, rx, ttl);
                let mut state = shared.lock();
                if state.epoch == epoch {
                    let status = result
                        .err()
                        .map_or(QrSessionState::Idle, QrSessionState::Error);
                    shared.end(&mut state, status);
                }
            });
        match spawn {
            Ok(server) => servers.push(server),
            Err(e) => {
                let mut state = self.shared.lock();
                if state.epoch == epoch {
                    self.shared
                        .end(&mut state, QrSessionState::Error(e.to_string()));
                }
            }
        }
    }
}

fn random_hex() -> io::Result<String> {
    let mut token = [0u8; 16];
    getrandom::getrandom(&mut token).map_err(|_| io::Error::other("Randomness unavailable"))?;
    Ok(format!("{:032x}", u128::from_be_bytes(token)))
}

fn qr_matrix(url: &str) -> Result<QrMatrix, String> {
    let code = QrCode::new(url).map_err(|e| e.to_string())?;
    Ok(QrMatrix {
        size: code.width(),
        modules: code
            .into_colors()
            .into_iter()
            .map(|c| c == Color::Dark)
            .collect(),
    })
}

fn lan_ip() -> Option<Ipv4Addr> {
    // UDP connect only selects a route. No packet is sent.
    let primary = || {
        let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
        socket.connect("1.1.1.1:80").ok()?;
        match socket.local_addr().ok()?.ip() {
            IpAddr::V4(ip) if ip.is_private() => Some(ip),
            _ => None,
        }
    };
    primary().or_else(adapter_ip)
}

fn adapter_ip() -> Option<Ipv4Addr> {
    let mut bytes = 0;
    // A u32 buffer provides the alignment of MIB_IPADDRTABLE and its flexible row array.
    let mut buffer = Vec::<u32>::new();
    for _ in 0..3 {
        let ptr = (!buffer.is_empty()).then_some(buffer.as_mut_ptr().cast::<MIB_IPADDRTABLE>());
        match unsafe { GetIpAddrTable(ptr, &mut bytes, false) } {
            n if n == ERROR_INSUFFICIENT_BUFFER.0 => buffer.resize((bytes as usize).div_ceil(4), 0),
            0 => {
                let table = ptr?;
                let count = buffer[0] as usize;
                let start = std::mem::offset_of!(MIB_IPADDRTABLE, table);
                if start + count * size_of::<MIB_IPADDRROW_XP>() > size_of_val(buffer.as_slice()) {
                    return None;
                }
                // SAFETY: checked the count against the allocated, initialized buffer above.
                let rows = unsafe {
                    std::slice::from_raw_parts(
                        std::ptr::addr_of!((*table).table).cast::<MIB_IPADDRROW_XP>(),
                        count,
                    )
                };
                return rows
                    .iter()
                    .filter(|row| {
                        u32::from(row.wType) & (MIB_IPADDR_DELETED | MIB_IPADDR_DISCONNECTED) == 0
                    })
                    .map(|row| Ipv4Addr::from(row.dwAddr.to_ne_bytes()))
                    .find(Ipv4Addr::is_private);
            }
            _ => return None,
        }
    }
    None
}

fn stage(paths: Vec<PathBuf>, current: impl Fn() -> bool) -> Vec<QrSendFile> {
    let mut files = Vec::new();
    for path in paths {
        if files.len() == MAX_QR_SEND_FILES || !current() {
            break;
        }
        if files.iter().any(|f: &QrSendFile| f.path == path) {
            continue;
        }
        if let Ok((_, size_bytes)) = open_source(&path) {
            files.push(QrSendFile {
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                path,
                size_bytes,
                download_count: 0,
            });
        }
    }
    files
}

fn serve(
    shared: &Arc<Shared>,
    epoch: u64,
    mode: QrMode,
    paths: Vec<PathBuf>,
    discover: fn() -> Option<Ipv4Addr>,
    rx: mpsc::Receiver<StageJob>,
    ttl: Duration,
) -> Result<(), String> {
    // Startup runs off the UI thread, before any listener or deadline exists.
    let files = stage(paths, || shared.lock().epoch == epoch);
    if mode == QrMode::Send && files.is_empty() {
        return Err("Choose a local file without links or junctions".into());
    }
    if mode == QrMode::Receive {
        let dir = shared.lock().view.output_dir.clone();
        pin_dirs(&dir).map_err(|e| e.to_string())?;
    }
    if shared.lock().epoch != epoch {
        return Ok(());
    }
    let ip = discover().ok_or(NO_LAN)?;
    let token = random_hex().map_err(|e| e.to_string())?;
    if shared.lock().epoch != epoch {
        return Ok(());
    }
    // Tests use a loopback-only listener. Production discovery only yields private IPv4.
    let bind_ip = if ip.is_loopback() {
        ip
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    let socket = TcpListener::bind((bind_ip, 0)).map_err(|e| e.to_string())?;
    socket.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = socket.local_addr().map_err(|e| e.to_string())?.port();
    let listener = Arc::new(Listener {
        socket: Mutex::new(Some(socket)),
        stopped: AtomicBool::new(false),
        server: thread::current(),
    });
    {
        let mut state = shared.lock();
        if state.epoch != epoch {
            return Ok(());
        }
        state.listener = Some(listener.clone());
    }
    let host = format!("{ip}:{port}");
    let url = format!("http://{host}/{token}");
    drop(token);
    let matrix = qr_matrix(&url)?;
    let expires_at = Instant::now() + ttl;
    {
        let mut state = shared.lock();
        if state.epoch != epoch {
            return Ok(());
        }
        state.expires_at = Some(expires_at);
        state.view.display_host = Some(host);
        state.view.url = Some(url);
        state.view.qr = Some(matrix);
        state.view.send_files = files;
        state.view.state = QrSessionState::Active;
        shared.active.store(true, Ordering::Release);
        shared.changed();
    }
    if mode == QrMode::Send {
        let shared = shared.clone();
        let listener = listener.clone();
        thread::Builder::new()
            .name("qr-stage".into())
            .spawn(move || {
                for job in rx {
                    if listener.stopped() {
                        break;
                    }
                    // Filesystem calls can stall indefinitely. Never hold a shared lock here.
                    let files = job(&listener);
                    let mut state = shared.lock();
                    if !state.live(epoch) {
                        break;
                    }
                    let current = &mut state.view.send_files;
                    let before = current.len();
                    for file in files {
                        if current.len() < MAX_QR_SEND_FILES
                            && !current.iter().any(|f| f.path == file.path)
                        {
                            current.push(file);
                        }
                    }
                    if current.len() != before {
                        shared.changed();
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }
    let result = accept_loop(shared, epoch, &listener, ip, expires_at);
    // Release the port before waiting for snapshot cleanup or a staging commit.
    listener.close();
    result
}

fn accept_loop(
    shared: &Arc<Shared>,
    epoch: u64,
    listener: &Listener,
    ip: Ipv4Addr,
    expires_at: Instant,
) -> Result<(), String> {
    while !listener.stopped() && Instant::now() < expires_at {
        let accepted = {
            let guard = listener.socket.lock().unwrap();
            let Some(socket) = guard.as_ref() else { break };
            socket.accept()
        };
        match accepted {
            Ok((socket, peer)) => {
                if let IpAddr::V4(addr) = peer.ip() {
                    if (addr.is_private() || addr.is_loopback())
                        && socket.local_addr().is_ok_and(|a| a.ip() == ip)
                    {
                        dispatch(shared, epoch, socket);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::park_timeout(
                    TICK.min(expires_at.saturating_duration_since(Instant::now())),
                );
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::ConnectionReset
                ) =>
            {
                continue;
            }
            Err(e) => return Err(format!("QR Drop stopped: {e}")),
        }
    }
    Ok(())
}

struct Connection {
    shared: Arc<Shared>,
    epoch: u64,
    socket: Arc<TcpStream>,
    reserved: u64,
}

fn dispatch(shared: &Arc<Shared>, epoch: u64, socket: TcpStream) {
    if socket.set_nonblocking(false).is_err()
        || socket.set_read_timeout(Some(TIMEOUT)).is_err()
        || socket.set_write_timeout(Some(TIMEOUT)).is_err()
    {
        return;
    }
    // Reserve a slot without taking the snapshot mutex on the accept thread.
    if shared
        .workers
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < MAX_WORKERS).then_some(n + 1)
        })
        .is_err()
    {
        return;
    }
    let worker = shared.clone();
    let spawned = thread::Builder::new()
        .name("qr-request".into())
        .spawn(move || {
            let socket = Arc::new(socket);
            let mut connection = Connection {
                shared: worker,
                epoch,
                socket: socket.clone(),
                reserved: 0,
            };
            {
                let mut state = connection.shared.lock();
                if !state.live(epoch) {
                    return;
                }
                state.clients.push(Client {
                    socket: socket.clone(),
                    progress: None,
                });
            }
            let mut input = BufReader::new(&*socket);
            if let Err(status) = connection.handle(&mut input) {
                let _ = reply(&socket, status, "text/plain", "");
            }
        });
    if spawned.is_err() {
        shared.workers.fetch_sub(1, Ordering::Release);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        if state.epoch == self.epoch {
            state.charged -= self.reserved;
            if let Some(i) = state
                .clients
                .iter()
                .position(|c| Arc::ptr_eq(&c.socket, &self.socket))
            {
                if state.clients.remove(i).progress.is_some() {
                    self.shared.changed();
                }
            }
        }
        self.shared.workers.fetch_sub(1, Ordering::Release);
    }
}

impl Connection {
    fn progress(&self, begin: Option<Progress>, bytes: u64) -> io::Result<()> {
        let mut state = self.shared.lock();
        if !state.live(self.epoch) {
            return Err(io::Error::other("Session ended"));
        }
        let client = state
            .clients
            .iter_mut()
            .find(|c| Arc::ptr_eq(&c.socket, &self.socket))
            .ok_or_else(|| io::Error::other("Connection closed"))?;
        if let Some(progress) = begin {
            client.progress = Some(progress);
        }
        if let Some(p) = &mut client.progress {
            p.bytes = bytes;
        }
        self.shared.changed();
        Ok(())
    }

    fn stream(
        &self,
        mut from: impl Read,
        mut to: impl Write,
        name: String,
        total: u64,
    ) -> io::Result<()> {
        let mut buffer = [0; CHUNK];
        let mut bytes = 0;
        self.progress(Some(Progress { name, bytes, total }), bytes)?;
        while bytes < total {
            let count = (total - bytes).min(CHUNK as u64) as usize;
            let n = from.read(&mut buffer[..count])?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            to.write_all(&buffer[..n])?;
            bytes += n as u64;
            self.progress(None, bytes)?;
        }
        Ok(())
    }

    fn handle(&mut self, input: &mut impl BufRead) -> Result<(), Status> {
        let head = read_head(input)?;
        let request = parse(&head)?;
        let (token, route) = request.target[1..]
            .split_once('/')
            .map_or((&request.target[1..], None), |(t, r)| (t, Some(r)));
        let mode = {
            let state = self.shared.lock();
            let secret = state
                .view
                .url
                .as_ref()
                .and_then(|url| url.rsplit('/').next())
                .ok_or(NOT_FOUND)?;
            if !state.live(self.epoch) || !ct_eq(secret.as_bytes(), token.as_bytes()) {
                return Err(NOT_FOUND);
            }
            if Some(request.host) != state.view.display_host.as_deref() {
                return Err(BAD_REQUEST);
            }
            state.view.mode
        };
        match (request.method, route, mode) {
            ("GET", None, _) => {
                let files = {
                    let state = self.shared.lock();
                    if !state.live(self.epoch) {
                        return Err(NOT_FOUND);
                    }
                    state.view.send_files.clone()
                };
                let page = mobile_page(mode, token, &files);
                let _ = reply(&self.socket, OK, "text/html; charset=utf-8", &page);
                Ok(())
            }
            ("GET", Some(route), QrMode::Send) => {
                let index = route
                    .strip_prefix("d/")
                    .filter(|i| i.bytes().all(|c| c.is_ascii_digit()))
                    .and_then(|i| i.parse::<usize>().ok())
                    .ok_or(NOT_FOUND)?;
                self.download(index)
            }
            ("POST", Some("upload"), QrMode::Receive) => self.upload(request, input),
            _ => Err(NOT_FOUND),
        }
    }

    fn download(&self, index: usize) -> Result<(), Status> {
        let file = {
            let state = self.shared.lock();
            if !state.live(self.epoch) {
                return Err(NOT_FOUND);
            }
            state.view.send_files.get(index).cloned().ok_or(NOT_FOUND)?
        };
        let (source, len) = open_source(&file.path).map_err(|_| NOT_FOUND)?;
        let disposition = format!("Content-Disposition: {}\r\n", disposition(&file.name));
        // Once headers are sent, a short body must close the connection without a second response.
        if headers(
            &self.socket,
            OK,
            "application/octet-stream",
            len,
            &disposition,
        )
        .is_ok()
            && self.stream(source, &*self.socket, file.name, len).is_ok()
        {
            let mut state = self.shared.lock();
            if state.live(self.epoch) {
                if let Some(item) = state
                    .view
                    .send_files
                    .iter_mut()
                    .find(|f| f.path == file.path)
                {
                    item.download_count = item.download_count.saturating_add(1);
                    item.size_bytes = len;
                    self.shared.changed();
                }
            }
        }
        Ok(())
    }

    fn upload(&mut self, request: Request<'_>, body: &mut impl Read) -> Result<(), Status> {
        if request.encoded {
            return Err(LENGTH_REQUIRED);
        }
        let len = request.length.ok_or(LENGTH_REQUIRED)?;
        if len == 0 || len > MAX_QR_UPLOAD_FILE_BYTES {
            return Err(TOO_LARGE);
        }
        let dir = {
            let mut state = self.shared.lock();
            if !state.live(self.epoch) {
                return Err(NOT_FOUND);
            }
            if len > MAX_QR_SESSION_UPLOAD_BYTES - state.charged {
                return Err(TOO_LARGE);
            }
            state.charged += len;
            self.reserved = len;
            state.view.output_dir.clone()
        };
        let name = sanitize(&decode(request.filename.unwrap_or("upload.bin")));
        let _pins = pin_dirs(&dir).map_err(|_| SAVE_FAILED)?;
        let mut part = PartialFile::create(&dir).map_err(|_| SAVE_FAILED)?;
        if request.expect_continue {
            write!(&*self.socket, "HTTP/1.1 100 Continue\r\n{SECURITY}\r\n")
                .map_err(|_| BAD_REQUEST)?;
        }
        self.stream(body, &part.file, name.clone(), len)
            .map_err(|_| SAVE_FAILED)?;
        let path = part
            .publish(&dir, &name, || self.shared.lock().live(self.epoch))
            .map_err(|_| SAVE_FAILED)?;
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        {
            let mut state = self.shared.lock();
            if !state.live(self.epoch) {
                return Err(NOT_FOUND);
            }
            part.committed = true;
            self.reserved = 0;
            state.view.received_files.push(QrReceivedFile {
                path,
                name: name.clone(),
                size_bytes: len,
            });
            self.shared.changed();
        }
        drop(part);
        let json = serde_json::json!({"ok": true, "name": name, "bytes": len});
        let _ = reply(&self.socket, OK, "application/json", &json.to_string());
        Ok(())
    }
}

type Status = &'static str;
const OK: Status = "200 OK";
const BAD_REQUEST: Status = "400 Bad Request";
const NOT_FOUND: Status = "404 Not Found";
const LENGTH_REQUIRED: Status = "411 Length Required";
const TOO_LARGE: Status = "413 Payload Too Large";
const SAVE_FAILED: Status = "500 Internal Server Error";

fn ct_eq(expected: &[u8], candidate: &[u8]) -> bool {
    // Length is public (32 hex characters). Always visit every byte of equal-length inputs.
    if expected.len() != candidate.len() {
        return false;
    }
    let mut diff = 0;
    for (&a, &b) in expected.iter().zip(candidate) {
        diff |= std::hint::black_box(a ^ b);
    }
    diff == 0
}

fn read_head(input: &mut impl BufRead) -> Result<String, Status> {
    let mut limited = input.take(MAX_HEADER as u64);
    let mut buf = Vec::new();
    loop {
        let n = limited
            .read_until(b'\n', &mut buf)
            .map_err(|_| BAD_REQUEST)?;
        if n < 2 || !buf.ends_with(b"\r\n") {
            return Err(BAD_REQUEST);
        }
        if n == 2 {
            buf.truncate(buf.len() - 2);
            return String::from_utf8(buf).map_err(|_| BAD_REQUEST);
        }
    }
}

#[derive(Debug)]
struct Request<'a> {
    method: &'a str,
    target: &'a str,
    host: &'a str,
    length: Option<u64>,
    filename: Option<&'a str>,
    encoded: bool,
    expect_continue: bool,
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_\x60|~".contains(&b))
}

fn parse(head: &str) -> Result<Request<'_>, Status> {
    let mut lines = head.strip_suffix("\r\n").ok_or(BAD_REQUEST)?.split("\r\n");
    let first = lines.next().ok_or(BAD_REQUEST)?;
    let mut parts = first.split(' ');
    let method = parts.next().ok_or(BAD_REQUEST)?;
    let target = parts.next().ok_or(BAD_REQUEST)?;
    if first.len() > 2048
        || !valid_token(method)
        || !target.starts_with('/')
        || !target.bytes().all(|b| b.is_ascii_graphic() && b != b'#')
        || !matches!(parts.next(), Some("HTTP/1.1" | "HTTP/1.0"))
        || parts.next().is_some()
    {
        return Err(BAD_REQUEST);
    }
    let mut req = Request {
        method,
        target,
        host: "",
        length: None,
        filename: None,
        encoded: false,
        expect_continue: false,
    };
    for line in lines {
        let (key, raw) = line.split_once(':').ok_or(BAD_REQUEST)?;
        if !valid_token(key) || raw.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return Err(BAD_REQUEST);
        }
        let value = raw.trim_matches([' ', '\t']);
        if key.eq_ignore_ascii_case("host") {
            if !req.host.is_empty()
                || value.is_empty()
                || value.len() > 255
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:-".contains(&b))
            {
                return Err(BAD_REQUEST);
            }
            req.host = value;
        } else if key.eq_ignore_ascii_case("content-length") {
            if req.length.is_some()
                || value.is_empty()
                || !value.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(BAD_REQUEST);
            }
            req.length = Some(value.parse().unwrap_or(u64::MAX));
        } else if key.eq_ignore_ascii_case("x-filename") {
            if req.filename.replace(value).is_some() {
                return Err(BAD_REQUEST);
            }
        } else if key.eq_ignore_ascii_case("transfer-encoding") {
            req.encoded = true;
        } else if key.eq_ignore_ascii_case("expect") {
            if !value.eq_ignore_ascii_case("100-continue") {
                return Err(BAD_REQUEST);
            }
            req.expect_continue = true;
        }
    }
    if req.host.is_empty() || (method == "GET" && (req.encoded || req.length.unwrap_or(0) != 0)) {
        return Err(BAD_REQUEST);
    }
    Ok(req)
}

const SECURITY: &str = "X-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'\r\n";

fn headers(
    mut socket: &TcpStream,
    status: Status,
    mime: &str,
    len: u64,
    extra: &str,
) -> io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\n{SECURITY}Content-Type: {mime}\r\nContent-Length: {len}\r\n{extra}\r\n");
    socket.write_all(head.as_bytes())
}

fn reply(mut socket: &TcpStream, status: Status, mime: &str, body: &str) -> io::Result<()> {
    headers(socket, status, mime, body.len() as u64, "")?;
    socket.write_all(body.as_bytes())
}

fn disposition(name: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    let mut ascii = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b".-_".contains(&b) {
            encoded.push(b as char);
            ascii.push(b as char);
        } else {
            write!(encoded, "%{b:02X}").unwrap();
            ascii.push(if b == b' ' { ' ' } else { '_' });
        }
    }
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

fn decode(value: &str) -> String {
    let mut bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    while !bytes.is_empty() {
        if let [b'%', hi, lo, rest @ ..] = bytes {
            if let (Some(a), Some(b)) = ((*hi as char).to_digit(16), (*lo as char).to_digit(16)) {
                decoded.push((a * 16 + b) as u8);
                bytes = rest;
                continue;
            }
        }
        decoded.push(bytes[0]);
        bytes = &bytes[1..];
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn reserved(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
    ) || base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn sanitize(input: &str) -> String {
    let leaf = input.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = leaf
        .chars()
        .filter(|c| {
            !c.is_control()
                && !r#":<>"/\|?*"#.contains(*c)
                && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() {
        return "upload.bin".into();
    }
    let (stem, ext) = clean.rsplit_once('.').unwrap_or((clean, ""));
    // Even with supplementary characters and a collision suffix, stay below 255 UTF-16 units.
    let mut name: String = stem.chars().take(100).collect();
    name.truncate(name.trim_end_matches([' ', '.']).len());
    // Truncation can expose a device name hidden behind a run of spaces.
    if reserved(&name) {
        name.insert(0, '_');
        if let Some((end, _)) = name.char_indices().nth(100) {
            name.truncate(end);
            name.truncate(name.trim_end_matches([' ', '.']).len());
        }
    }
    if !ext.is_empty() {
        name.push('.');
        name.extend(ext.chars().take(20));
    }
    name.truncate(name.trim_end_matches([' ', '.']).len());
    if name.is_empty() || reserved(&name) {
        return "upload.bin".into();
    }
    name
}

// The converter's directory validator checks drive type and every path component.
// Reopen from root without delete/write sharing and keep these pins through use.
fn pin_dirs(dir: &Path) -> io::Result<Vec<File>> {
    validate_local_output_dir(dir).map_err(io::Error::other)?;
    let normalized: PathBuf = dir.components().collect();
    let mut pins = Vec::new();
    for ancestor in normalized.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let file = File::options()
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(ancestor)?;
        let meta = file.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::Error::other("Choose a local folder without links"));
        }
        pins.push(file);
    }
    Ok(pins)
}

fn open_source(path: &Path) -> io::Result<(File, u64)> {
    let invalid = || io::Error::other("Choose a local regular file without links");
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)?;
    if reserved(name) || name.contains(':') || name.ends_with([' ', '.']) {
        return Err(invalid());
    }
    let _pins = pin_dirs(path.parent().ok_or_else(invalid)?)?;
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(invalid());
    }
    Ok((file, meta.len()))
}

struct PartialFile {
    file: File,
    committed: bool,
}

impl PartialFile {
    fn create(dir: &Path) -> io::Result<Self> {
        let path = dir.join(format!("{}.chalzpart", random_hex()?));
        let file = File::options()
            .create_new(true)
            .write(true)
            .access_mode((FILE_GENERIC_WRITE | DELETE).0)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        Ok(Self {
            file,
            committed: false,
        })
    }

    fn publish(&self, dir: &Path, name: &str, live: impl Fn() -> bool) -> io::Result<PathBuf> {
        let (stem, extension) = name.rfind('.').map_or((name, ""), |i| name.split_at(i));
        for n in 0u32.. {
            if !live() {
                return Err(io::Error::other("Session ended"));
            }
            let dest = if n == 0 {
                dir.join(name)
            } else {
                dir.join(format!("{stem} ({n}){extension}"))
            };
            match self.rename_new(&dest) {
                Ok(()) => return Ok(dest),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("No available filename"))
    }

    // FILE_RENAME_INFO with ReplaceIfExists = FALSE claims the name atomically.
    // Rename by handle, never by reopening an attacker-replaceable temporary path.
    fn rename_new(&self, dest: &Path) -> io::Result<()> {
        let wide: Vec<u16> = dest.as_os_str().encode_wide().collect();
        let bytes = size_of_val(wide.as_slice());
        let len = size_of::<FILE_RENAME_INFO>() + bytes;
        let mut buf = vec![0usize; len.div_ceil(size_of::<usize>())];
        let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        // SAFETY: aligned, zeroed storage covers the header, UTF-16 path and trailing NUL.
        unsafe {
            (*info).FileNameLength = bytes as u32;
            std::ptr::copy_nonoverlapping(
                wide.as_ptr(),
                std::ptr::addr_of_mut!((*info).FileName).cast(),
                wide.len(),
            );
            SetFileInformationByHandle(
                HANDLE(self.file.as_raw_handle()),
                FileRenameInfo,
                info.cast(),
                len as u32,
            )
            // io::Error expects the Win32 code, not the HRESULT wrapper.
            .map_err(|e| match WIN32_ERROR::from_error(&e) {
                Some(code) => io::Error::from_raw_os_error(code.0 as i32),
                None => io::Error::other(e),
            })
        }
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        if !self.committed {
            let info = FILE_DISPOSITION_INFO {
                DeleteFile: BOOLEAN(1),
            };
            // The handle has DELETE access and is still exclusive, even after a cancelled rename.
            unsafe {
                let _ = SetFileInformationByHandle(
                    HANDLE(self.file.as_raw_handle()),
                    FileDispositionInfo,
                    std::ptr::from_ref(&info).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                );
            }
        }
    }
}

fn html_escape(name: &str) -> String {
    name.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn readable(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if size < 1024.0 || unit == "TiB" {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.0;
    }
    unreachable!()
}

fn mobile_page(mode: QrMode, token: &str, files: &[QrSendFile]) -> String {
    use std::fmt::Write;
    let mut html = String::from(
        r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>QR Drop · ChalzDock</title>
<style>
*{box-sizing:border-box}body{margin:0;background:radial-gradient(ellipse at 80% 0,#303036,transparent 65%),#121317;color:#f5f7fb;font:16px/1.45 system-ui;min-height:100vh;color-scheme:dark}
main{max-width:34rem;margin:auto;padding:10vh 20px}small,p{color:#b7bac3}small{letter-spacing:.14em;font-weight:600}h1{margin:.3em 0;font-size:2rem;letter-spacing:-.04em}p{margin:0 0 2em}
section{border-radius:16px;background:#18181ba8;border:1px solid #ffffff20;backdrop-filter:blur(14px)}
article{padding:16px;display:flex;align-items:center;gap:12px}article+article{border-top:1px solid #ffffff19}
span{flex:1;overflow-wrap:anywhere}em{display:block;color:#b7bac3;font:14px/1.6 system-ui;font-variant-numeric:tabular-nums}
a,input::file-selector-button{padding:12px 16px;color:#121317;background:#e4e4e7;border:0;border-radius:12px;text-decoration:none;font:600 15px system-ui;cursor:pointer}a:active{opacity:.75}input{width:100%;margin-bottom:20px;font:15px system-ui}progress{width:100%;accent-color:#e4e4e7}
</style><main><small>CHALZDOCK · QR DROP</small>"#,
    );
    match mode {
        QrMode::Send => {
            html.push_str("<h1>From your PC</h1><p>Choose a file to download.</p><section>");
            for (index, file) in files.iter().enumerate() {
                write!(html, r#"<article><span>{}<em>{}</em></span><a download href="/{token}/d/{index}">Download</a></article>"#,
                    html_escape(&file.name), readable(file.size_bytes)).unwrap();
            }
            html.push_str("</section>");
        }
        QrMode::Receive => {
            html.push_str(r#"<h1>Send to PC</h1><p>512 MiB per file · 1 GiB per session</p>
<input type="file" multiple aria-label="Choose files to send"><section aria-live="polite"></section>
<script>
const picker=document.querySelector('input'),list=document.querySelector('section');
picker.onchange=async()=>{
 picker.disabled=true;
 for(const file of Array.from(picker.files)){
  const row=document.createElement('article'),label=document.createElement('span'),status=document.createElement('em'),bar=document.createElement('progress');
  label.textContent=file.name;label.append(status,bar);row.append(label);list.append(row);
  bar.max=file.size||1;bar.value=0;status.textContent='Sending…';
  try{
   const xhr=new XMLHttpRequest();
   xhr.open('POST',location.pathname+'/upload');
   xhr.setRequestHeader('X-Filename',encodeURIComponent(file.name));
   xhr.upload.onprogress=e=>bar.value=e.loaded;
   await new Promise((done,fail)=>{xhr.onloadend=done;xhr.onerror=fail;xhr.send(file)});
   status.textContent=xhr.status===200?'Sent to PC ✓':xhr.status===413?'Empty file or size limit exceeded':'Could not send';
  }catch{status.textContent='Connection lost'}finally{bar.remove()}
 }
 picker.value='';picker.disabled=false;
};
</script>"#);
        }
    }
    html.push_str("</main></html>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::net::SocketAddr;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("chalz-qr-{}", random_hex().unwrap()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn parts(&self) -> usize {
            fs::read_dir(&self.0)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "chalzpart"))
                .count()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn wait_for(mut condition: impl FnMut() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "condition timed out"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    struct Endpoint {
        host: String,
        token: String,
    }

    impl Endpoint {
        fn start(service: &QrTransferService, dir: &TempDir, paths: Vec<PathBuf>) -> Self {
            Self::with_ttl(service, dir, paths, SESSION_TTL)
        }

        fn with_ttl(
            service: &QrTransferService,
            dir: &TempDir,
            paths: Vec<PathBuf>,
            ttl: Duration,
        ) -> Self {
            let mode = if paths.is_empty() {
                QrMode::Receive
            } else {
                QrMode::Send
            };
            service.start(
                mode,
                paths,
                Some(dir.0.clone()),
                || Some(Ipv4Addr::LOCALHOST),
                ttl,
            );
            wait_for(|| service.snapshot().state != QrSessionState::Idle);
            let view = service.snapshot();
            assert_eq!(view.state, QrSessionState::Active);
            assert!(service.is_active());
            assert!((1..=QR_SESSION_TTL_SECS).contains(&view.remaining_secs));
            let host = view.display_host.unwrap();
            let token = view
                .url
                .unwrap()
                .strip_prefix(&format!("http://{host}/"))
                .unwrap()
                .to_owned();
            assert_eq!(token.len(), 32);
            assert!(token
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            assert!(!host.contains(&token));
            Self { host, token }
        }

        fn connect(&self) -> TcpStream {
            let socket = TcpStream::connect(&self.host).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket
        }

        fn begin(&self, method: &str, path: &str, headers: &str, body: &[u8]) -> TcpStream {
            let mut socket = self.connect();
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\n{headers}\r\n",
                self.host
            );
            socket.write_all(request.as_bytes()).unwrap();
            socket.write_all(body).unwrap();
            socket
        }

        fn get(&self, suffix: &str) -> (String, Vec<u8>) {
            response(self.begin("GET", &format!("/{}{suffix}", self.token), "", &[]))
        }

        fn post(&self, headers: &str, body: &[u8]) -> TcpStream {
            self.begin("POST", &format!("/{}/upload", self.token), headers, body)
        }
    }

    fn response(mut socket: TcpStream) -> (String, Vec<u8>) {
        let mut raw = Vec::new();
        socket.read_to_end(&mut raw).unwrap();
        let offset = raw.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
        let header = String::from_utf8(raw[..offset].to_vec()).unwrap();
        for required in [
            "X-Content-Type-Options: nosniff",
            "Cache-Control: no-store",
            "Referrer-Policy: no-referrer",
            "Connection: close",
        ] {
            assert!(header.contains(required), "{header}");
        }
        let body = raw.split_off(offset);
        assert!(header.contains(&format!("Content-Length: {}\r\n", body.len())));
        (header, body)
    }

    #[test]
    fn matrix_and_token_comparison() {
        let matrix =
            qr_matrix("http://192.168.0.10:9999/0123456789abcdef0123456789abcdef").unwrap();
        assert!(matrix.size >= 21);
        assert_eq!(matrix.modules.len(), matrix.size * matrix.size);
        assert!(matrix.modules.iter().any(|&v| v));
        assert!(matrix.modules.iter().any(|&v| !v));
        assert!(ct_eq(b"abcd", b"abcd"));
        assert!(!ct_eq(b"abcd", b"ab"));
        assert!(!ct_eq(b"abcd", b"xbcd"));
        assert!(!ct_eq(b"abcd", b"abcx"));
    }

    #[test]
    fn filename_is_a_safe_windows_leaf_and_disposition_is_header_safe() {
        for (input, output) in [
            ("../../evil.exe", "evil.exe"),
            (r"C:\dir\CON.txt", "_CON.txt"),
            ("coM9.tar.gz", "_coM9.tar.gz"),
            ("lpt1", "_lpt1"),
            ("LPT¹.txt", "_LPT¹.txt"),
            ("NUL .pdf", "_NUL.pdf"),
            ("AUX", "_AUX"),
            ("PRN.zip", "_PRN.zip"),
            ("COM10", "COM10"),
            (" .ok:?\0\r\n.txt. ", "ok.txt"),
            ("...", "upload.bin"),
            ("..%2F%5C%2E%2E%2F%00a%20b.txt", "a b.txt"),
            ("f%C3%B6o%2B.txt", "föo+.txt"),
        ] {
            assert_eq!(sanitize(&decode(input)), output, "{input:?}");
        }
        assert_eq!(
            sanitize(&format!("{}.bin", "😀".repeat(180))),
            format!("{}.bin", "😀".repeat(100))
        );
        let header = disposition("a\"\r\nb中.png");
        assert!(!header.contains(['\r', '\n']));
        assert!(header.contains("filename*=UTF-8''a%22%0D%0Ab%E4%B8%AD.png"));
    }

    #[test]
    fn loopback_send_escapes_names_streams_exact_bytes_and_counts() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let path = dir.0.join("Ada & Bob's 文.bin");
        let bytes: Vec<u8> = (0..CHUNK * 2 + 79).map(|n| n as u8).collect();
        fs::write(&path, &bytes).unwrap();
        let ep = Endpoint::start(&service, &dir, vec![path.clone()]);
        let (head, page) = ep.get("");
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        let page = String::from_utf8(page).unwrap();
        assert!(page.contains("Ada &amp; Bob&#39;s 文.bin"));
        assert!(page.contains(&format!("/{}/d/0", ep.token)));
        assert!(page.contains("128.1 KiB"));
        assert!(!page.contains(&dir.0.to_string_lossy().into_owned()));
        assert_eq!(
            html_escape("<img src=\"x\">"),
            "&lt;img src=&quot;x&quot;&gt;"
        );
        let version = service.version();
        let (head, body) = ep.get("/d/0");
        assert!(head.contains("Content-Type: application/octet-stream"));
        assert!(head.contains("Content-Disposition: attachment; filename=\""));
        assert!(head.contains("filename*=UTF-8''Ada%20%26%20Bob%27s%20%E6%96%87.bin"));
        assert_eq!(body, bytes);
        assert!(service.version() > version);
        assert_eq!(service.snapshot().send_files[0].download_count, 1);
        assert!(service.snapshot().active_transfer_name.is_none());
        fs::remove_file(&path).unwrap();
        assert!(ep.get("/d/0").0.starts_with("HTTP/1.1 404"));
        assert_eq!(service.snapshot().send_files[0].download_count, 1);
        assert!(response(ep.post("Content-Length: 1\r\n", b"x"))
            .0
            .starts_with("HTTP/1.1 404"));
        service.shutdown();
    }

    #[test]
    fn receive_exact_bytes_and_deduplicate_without_clobbering() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let ep = Endpoint::start(&service, &dir, vec![]);
        let page = String::from_utf8(ep.get("").1).unwrap();
        assert!(page.contains("type=\"file\" multiple"));
        assert!(page.contains("Sent to PC ✓"));
        assert!(ep.get("/d/0").0.starts_with("HTTP/1.1 404"));
        let bytes = vec![0xAB; CHUNK + 23];
        let original = dir.0.join("你好.bin");
        fs::write(&original, b"keep me").unwrap();
        for n in 1..=2 {
            let hdr = format!(
                "Content-Length: {}\r\nX-Filename: ..%2F%E4%BD%A0%E5%A5%BD.bin\r\n",
                bytes.len()
            );
            let (header, body) = response(ep.post(&hdr, &bytes));
            assert!(header.starts_with("HTTP/1.1 200"), "{header}");
            assert!(header.contains("Content-Type: application/json"));
            let name = format!("你好 ({n}).bin");
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({"ok":true, "name":name, "bytes":bytes.len()})
            );
            assert_eq!(fs::read(dir.0.join(&name)).unwrap(), bytes);
            let files = service.snapshot().received_files;
            assert_eq!(files.len(), n);
            assert_eq!(files[n - 1].name, name);
            assert_eq!(files[n - 1].size_bytes, bytes.len() as u64);
            assert_eq!(files[n - 1].path, dir.0.join(&name));
        }
        assert_eq!(fs::read(original).unwrap(), b"keep me");
        assert_eq!(dir.parts(), 0);
        service.stop();
        let stopped = service.snapshot();
        assert_eq!(stopped.received_files.len(), 2);
        assert_eq!(stopped.output_dir, dir.0);
        assert_eq!(stopped.state, QrSessionState::Idle);
        assert!(!service.is_active());
        assert!(stopped.url.is_none() && stopped.qr.is_none() && stopped.display_host.is_none());
        service.clear();
        assert!(service.snapshot().received_files.is_empty());
        service.shutdown();
    }

    #[test]
    fn replacing_a_staged_folder_with_a_junction_cannot_redirect_either_transfer() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let chosen = dir.0.join("chosen");
        let other = dir.0.join("other");
        fs::create_dir(&chosen).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(chosen.join("staged.txt"), b"staged").unwrap();
        fs::write(other.join("staged.txt"), b"do not share").unwrap();
        let swap = || {
            fs::rename(&chosen, dir.0.join("original")).unwrap();
            let result = std::process::Command::new("cmd.exe")
                .args(["/D", "/C", "mklink", "/J", "chosen", "other"])
                .current_dir(&dir.0)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        };
        let send = Endpoint::start(&service, &dir, vec![chosen.join("staged.txt")]);
        swap();
        let (status, body) = send.get("/d/0");
        assert!(status.starts_with("HTTP/1.1 404") && body.is_empty());
        assert!(service.set_output_dir(chosen.clone()).is_err());
        fs::remove_dir(&chosen).unwrap();
        fs::rename(dir.0.join("original"), &chosen).unwrap();
        let receive = Endpoint::start(&service, &dir, vec![]);
        service.set_output_dir(chosen.clone()).unwrap();
        swap();
        let (status, _) = response(receive.post("Content-Length: 1\r\n", b"x"));
        assert!(status.starts_with("HTTP/1.1 500"));
        assert_eq!(fs::read_dir(other).unwrap().count(), 1);
        assert!(service.snapshot().received_files.is_empty());
        service.shutdown();
    }

    #[test]
    fn simultaneous_uploads_claim_distinct_names_and_exact_lengths() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let ep = Endpoint::start(&service, &dir, vec![]);
        let mut a = ep.post("X-Filename: CON.txt\r\nContent-Length: 2\r\n", b"a");
        let mut b = ep.post("X-Filename: CON.txt\r\nContent-Length: 2\r\n", b"b");
        wait_for(|| dir.parts() == 2);
        a.write_all(b"1").unwrap();
        b.write_all(b"2").unwrap();
        assert!(response(a).0.starts_with("HTTP/1.1 200"));
        assert!(response(b).0.starts_with("HTTP/1.1 200"));
        let mut files = [
            fs::read(dir.0.join("_CON.txt")).unwrap(),
            fs::read(dir.0.join("_CON (1).txt")).unwrap(),
        ];
        files.sort();
        assert_eq!(files, [b"a1", b"b2"]);
        assert_eq!(service.snapshot().received_files.len(), 2);
        assert_eq!(dir.parts(), 0);
        service.shutdown();
    }

    #[test]
    fn truncated_stems_cannot_become_windows_device_names() {
        for device in [
            "CON", "pRn", "AUX", "nul", "COM1", "COM9", "lpt1", "LPT9", "LPT²",
        ] {
            // The non-space suffix makes the original stem legal. It disappears at 100 chars.
            let name = sanitize(&format!("{device}{}suffix.txt", " ".repeat(105)));
            assert_eq!(name, format!("_{device}.txt"));
            assert!(!reserved(&name));
        }
        assert_eq!(sanitize(&format!("CON{}.txt", " ".repeat(105))), "_CON.txt");
        assert_eq!(
            sanitize(&format!("COM1.{}", "a".repeat(120))),
            format!("_COM1.{}", "a".repeat(20))
        );
        let long = sanitize(&format!("LPT9.{}.txt", "界".repeat(120)));
        assert!(!reserved(&long));
        assert_eq!(long.rsplit_once('.').unwrap().0.chars().count(), 100);
    }

    // Stall a job in the real staging queue, without depending on filesystem latency.
    fn block_staging(service: &QrTransferService, file: PathBuf) -> mpsc::Sender<()> {
        let (entered, ready) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let queue = service.shared.lock().additions.clone().unwrap();
        queue
            .send(Box::new(move |_| {
                entered.send(()).unwrap();
                let _ = gate.recv_timeout(Duration::from_secs(5));
                // Simulate a successful open that returned after cancellation.
                stage(vec![file], || true)
            }))
            .unwrap();
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        resume
    }

    #[test]
    fn last_removal_cancels_pending_additions_and_does_not_reshare_on_restart() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let removed = dir.0.join("removed.txt");
        let kept = dir.0.join("next.txt");
        fs::write(&removed, b"old").unwrap();
        fs::write(&kept, b"new").unwrap();
        let old = Endpoint::start(&service, &dir, vec![removed.clone()]);
        let listener = Arc::downgrade(service.shared.lock().listener.as_ref().unwrap());
        let resume = block_staging(&service, removed.clone());
        service.add_send_files(vec![removed.clone()]);
        service.remove_send_file(0);
        let view = service.snapshot();
        assert_eq!(view.state, QrSessionState::Idle);
        assert!(view.send_files.is_empty() && view.url.is_none());
        assert!(!service.is_active());
        assert!(service.shared.lock().listener.is_none());

        let new = Endpoint::start(&service, &dir, vec![kept.clone()]);
        assert_ne!(old.token, new.token);
        resume.send(()).unwrap();
        wait_for(|| listener.upgrade().is_none());
        service.add_send_files(vec![kept.clone()]);
        assert_eq!(new.get("/d/0").1, b"new");
        assert!(new.get("/d/1").0.starts_with("HTTP/1.1 404"));
        assert_eq!(service.snapshot().send_files.len(), 1);
        service.clear_send_files();
        assert!(!service.is_active());
        assert!(service.snapshot().send_files.is_empty());
        // An idle list must be editable without starting a listener.
        let files = stage(vec![removed, kept.clone()], || true);
        service.shared.lock().view.send_files = files;
        service.remove_send_file(0);
        assert_eq!(service.snapshot().send_files[0].path, kept);
        service.remove_send_file(0);
        assert!(service.snapshot().send_files.is_empty());
        assert!(!service.is_active());
        service.shutdown();
    }

    #[test]
    fn expiry_closes_port_during_stalled_staging_even_if_snapshot_is_locked() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let path = dir.0.join("staged.txt");
        fs::write(&path, b"available").unwrap();
        let ep = Endpoint::with_ttl(
            &service,
            &dir,
            vec![path.clone()],
            Duration::from_millis(900),
        );
        let resume = block_staging(&service, path.clone());
        service.add_send_files(vec![path]);
        assert_eq!(ep.get("/d/0").1, b"available");
        let state = service.shared.lock();
        let listener = state.listener.as_ref().unwrap();
        let staging = Arc::downgrade(listener);
        let expires = state.expires_at.unwrap();
        assert!(Instant::now() < expires);
        // A busy snapshot can delay updating the UI, never closing the port.
        while listener.socket.lock().unwrap().is_some() {
            assert!(
                Instant::now() < expires + Duration::from_millis(200),
                "listener outlived deadline"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert!(Instant::now() >= expires);
        assert!(
            TcpStream::connect_timeout(&ep.host.parse().unwrap(), Duration::from_millis(100))
                .is_err()
        );
        drop(state);
        wait_for(|| !service.is_active());
        resume.send(()).unwrap();
        wait_for(|| staging.upgrade().is_none());
        assert!(service.snapshot().send_files.is_empty());
        assert_eq!(service.snapshot().state, QrSessionState::Idle);
        service.shutdown();
    }

    #[test]
    fn bad_token_is_indistinguishable_from_missing_token() {
        let dir = TempDir::new();
        let path = dir.0.join("private-document.txt");
        fs::write(&path, b"private contents").unwrap();
        let service = QrTransferService::new();
        let ep = Endpoint::start(&service, &dir, vec![path]);
        let missing = response(ep.begin("GET", "/", "", &[]));
        assert!(missing.0.starts_with("HTTP/1.1 404 Not Found"));
        assert_eq!(missing.1, b"");
        assert!(!missing.0.contains("Chalz"));
        let wrong = format!("/{}x/d/0", &ep.token[..31]);
        for path in [wrong.as_str(), "/d/0", "/upload", "/favicon.ico"] {
            assert_eq!(response(ep.begin("GET", path, "", &[])), missing);
        }
        assert_eq!(response(ep.begin("POST", "/upload", "", &[])), missing);
        assert_eq!(service.snapshot().send_files[0].download_count, 0);
        service.shutdown();
    }

    #[test]
    fn strict_header_syntax_size_host_and_framing() {
        for input in [
            "GET / HTTP/1.1\nHost: abc\n\n",
            "GET / HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nHost : abc\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: abc\r\nHost: abc\r\n\r\n",
            "GET  / HTTP/1.1\r\nHost: abc\r\n\r\n",
            "GET / HTTP/2\r\nHost: abc\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: abc\r\nX-File: bad\0file\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: abc\r\nContent-Length: +1\r\n\r\n",
            "POST / HTTP/1.1\r\nHost: abc\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n",
        ] {
            let read = read_head(&mut input.as_bytes());
            assert_eq!(
                read.as_ref()
                    .map_err(|e| *e)
                    .and_then(|s| parse(s))
                    .unwrap_err(),
                BAD_REQUEST
            );
        }
        let mut large = format!(
            "GET / HTTP/1.1\r\nHost: abc\r\nTest: {}\r\n\r\n",
            "x".repeat(MAX_HEADER)
        );
        assert_eq!(read_head(&mut large.as_bytes()).unwrap_err(), BAD_REQUEST);
        large = format!("GET /{} HTTP/1.1\r\nHost: abc\r\n", "x".repeat(2048));
        assert_eq!(parse(&large).unwrap_err(), BAD_REQUEST);
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let ep = Endpoint::start(&service, &dir, vec![]);
        let mut s = ep.connect();
        write!(s, "GET /{} HTTP/1.1\r\nHost: wrong.test\r\n\r\n", ep.token).unwrap();
        assert!(response(s).0.starts_with("HTTP/1.1 400"));
        for (hdr, status) in [
            ("", LENGTH_REQUIRED),
            ("Transfer-Encoding: chunked\r\n", LENGTH_REQUIRED),
            (
                "Transfer-Encoding: chunked\r\nContent-Length: 2\r\n",
                LENGTH_REQUIRED,
            ),
            ("Content-Length: 0\r\n", TOO_LARGE),
            ("Content-Length: 536870913\r\n", TOO_LARGE),
            ("Content-Length: 123456789012345678901\r\n", TOO_LARGE),
            ("Content-Length: -1\r\n", BAD_REQUEST),
        ] {
            let (head, _) = response(ep.post(hdr, &[]));
            assert!(head.starts_with(&format!("HTTP/1.1 {status}")), "{head}");
        }
        assert_eq!(dir.parts(), 0);
        assert!(service.snapshot().received_files.is_empty());
        service.shutdown();
    }

    #[test]
    fn concurrent_uploads_reserve_quota_and_disconnect_releases_it() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let ep = Endpoint::start(&service, &dir, vec![]);
        let header = format!("Content-Length: {MAX_QR_UPLOAD_FILE_BYTES}\r\n");
        let a = ep.post(&header, b"a");
        let b = ep.post(&header, b"b");
        wait_for(|| dir.parts() == 2 && service.snapshot().active_transfer_bytes == 1);
        let snapshot = service.snapshot();
        assert_eq!(snapshot.active_transfer_total, MAX_QR_UPLOAD_FILE_BYTES);
        assert_eq!(snapshot.active_transfer_name.as_deref(), Some("upload.bin"));
        assert!(response(ep.post("Content-Length: 1\r\n", &[]))
            .0
            .starts_with("HTTP/1.1 413"));
        a.shutdown(Shutdown::Both).unwrap();
        b.shutdown(Shutdown::Both).unwrap();
        wait_for(|| dir.parts() == 0 && service.snapshot().active_transfer_name.is_none());
        assert!(service.snapshot().received_files.is_empty());
        assert_eq!(service.shared.lock().charged, 0);
        assert!(response(ep.post("Content-Length: 1\r\n", b"z"))
            .0
            .starts_with("HTTP/1.1 200"));
        assert_eq!(fs::read(dir.0.join("upload.bin")).unwrap(), b"z");
        assert_eq!(service.shared.lock().charged, 1);
        service.shutdown();
    }

    #[test]
    fn stop_closes_socket_and_shutdown_interrupts_stalled_workers() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        assert_eq!(service.snapshot().state, QrSessionState::Idle);
        assert!(service.shared.lock().listener.is_none());
        assert!(!service.is_active());
        let ep = Endpoint::start(&service, &dir, vec![]);
        let sockets: Vec<_> = (0..MAX_WORKERS)
            .map(|_| ep.post("Content-Length: 99\r\n", b"x"))
            .collect();
        wait_for(|| dir.parts() == MAX_WORKERS);
        let mut excess = ep.connect();
        let mut byte = [0];
        let read = excess.read(&mut byte);
        assert!(
            matches!(read, Ok(0))
                || read.is_err_and(|e| e.kind() == io::ErrorKind::ConnectionReset)
        );
        assert_eq!(service.shared.workers.load(Ordering::Acquire), MAX_WORKERS);
        let start = Instant::now();
        service.shutdown();
        assert!(
            start.elapsed() < Duration::from_millis(150),
            "{:?}",
            start.elapsed()
        );
        assert!(service.servers.lock().unwrap().is_empty());
        assert!(!service.is_active());
        assert_eq!(service.snapshot().remaining_secs, 0);
        assert!(service.snapshot().url.is_none());
        assert_eq!(dir.parts(), 0);
        assert!(service.snapshot().received_files.is_empty());
        let addr: SocketAddr = ep.host.parse().unwrap();
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(100)).is_err());
        drop(sockets);
    }

    #[test]
    fn restarting_invalidates_old_token_cancels_body_and_expires() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let old = Endpoint::start(&service, &dir, vec![]);
        let _stalled = old.post("Content-Length: 1024\r\n", b"partial");
        wait_for(|| dir.parts() == 1);
        let new = Endpoint::with_ttl(&service, &dir, vec![], Duration::from_millis(500));
        assert_ne!(old.token, new.token);
        assert!(
            response(new.begin("GET", &format!("/{}", old.token), "", &[]))
                .0
                .starts_with("HTTP/1.1 404")
        );
        wait_for(|| dir.parts() == 0);
        assert!(service.snapshot().received_files.is_empty());
        assert_eq!(service.shared.lock().charged, 0);
        wait_for(|| !service.is_active());
        assert_eq!(service.snapshot().state, QrSessionState::Idle);
        assert!(service.shared.lock().listener.is_none());
        service.shutdown();
    }

    #[test]
    fn stage_valid_files_only_and_stop_on_last_removal() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        let paths: Vec<_> = (0..MAX_QR_SEND_FILES + 2)
            .map(|n| {
                let path = dir.0.join(format!("{n}.bin"));
                fs::write(&path, [n as u8]).unwrap();
                path
            })
            .collect();
        let ep = Endpoint::start(
            &service,
            &dir,
            vec![paths[0].clone(), paths[0].clone(), dir.0.clone()],
        );
        assert_eq!(service.snapshot().send_files.len(), 1);
        service.add_send_files(paths.clone());
        wait_for(|| service.snapshot().send_files.len() == MAX_QR_SEND_FILES);
        service.remove_send_file(usize::MAX);
        service.remove_send_file(0);
        assert_eq!(ep.get("/d/0").1, [1]);
        for _ in 1..MAX_QR_SEND_FILES {
            service.remove_send_file(0);
        }
        assert_eq!(service.snapshot().state, QrSessionState::Idle);
        assert!(service.snapshot().url.is_none());
        assert!(!service.is_active());
        service.shutdown();
    }

    #[test]
    fn errors_for_no_lan_unsafe_paths_and_failed_set_leave_no_listener() {
        let dir = TempDir::new();
        let service = QrTransferService::new();
        assert_eq!(service.set_output_dir(dir.0.clone()).unwrap(), dir.0);
        assert!(service
            .set_output_dir(PathBuf::from(r"\\server\share"))
            .is_err());
        assert_eq!(service.snapshot().output_dir, dir.0);
        service.start(QrMode::Receive, vec![], None, || None, SESSION_TTL);
        wait_for(|| service.snapshot().state == QrSessionState::Error(NO_LAN.into()));
        assert!(service.shared.lock().listener.is_none());
        for path in [
            r"\\server\share\file",
            r"C:foo",
            r"\\?\C:\secret",
            r"C:\Windows\..\file",
            r"C:\file:stream",
        ] {
            assert!(open_source(Path::new(path)).is_err(), "{path}");
        }
        service.start_send(vec![dir.0.clone()]);
        wait_for(|| matches!(service.snapshot().state, QrSessionState::Error(_)));
        service.start_receive(Some(PathBuf::from("relative")));
        wait_for(|| matches!(service.snapshot().state, QrSessionState::Error(_)));
        assert!(service.shared.lock().listener.is_none());
        service.shutdown();
    }
}
