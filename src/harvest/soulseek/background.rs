//! The native session lives in a separate process. The UI owns one control
//! connection. Losing that connection stops the session unless it explicitly
//! requested a detach. No credentials are passed on the command line.

use super::backend::*;
use super::NativeSoulseekBackend;
use crate::harvest::nicotine::NicotineConfig;
use crate::harvest::slskd::{
    SlskdFileResult, SlskdServerStatus, SlskdTransferFile, SoulseekLoginStatus,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_FRAME: usize = 128 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize, Deserialize)]
enum Request {
    Attach,
    Stop,
    Detach,
    Connect {
        username: String,
        password: String,
        policy: SharePolicy,
        port: u16,
        limit: u32,
    },
    Health,
    LoginStatus,
    Search(String),
    Results(String),
    Delete(String),
    Download(String, String, u64),
    Cancel(String, String),
    Transfers,
    DownloadsDir,
    Snapshot(bool),
    Policy(SharePolicy),
    Limit(u32),
    Scan,
}

fn send<T: Serialize>(stream: &mut UnixStream, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Soulseek response too large",
        ));
    }
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)
}

fn receive<T: DeserializeOwned>(stream: &mut UnixStream) -> io::Result<T> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let size = u32::from_be_bytes(length) as usize;
    if size > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Soulseek frame",
        ));
    }
    let mut data = vec![0; size];
    stream.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

fn socket_path() -> io::Result<PathBuf> {
    let path = NicotineConfig::orchestria_ini_path().with_file_name("soulseek-session");
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Missing user config directory",
        ));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::DirBuilder::new().mode(0o700).create(&path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        other => other?,
    }
    let meta = fs::symlink_metadata(&path)?;
    // SAFETY: geteuid reads the effective user ID and takes no arguments.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Soulseek session directory must be private",
        ));
    }
    Ok(path.join("control"))
}

fn open(path: &Path) -> io::Result<Option<UnixStream>> {
    match UnixStream::connect(path) {
        Ok(stream) => {
            stream.set_read_timeout(Some(TIMEOUT))?;
            stream.set_write_timeout(Some(TIMEOUT))?;
            Ok(Some(stream))
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn start(path: &Path) -> io::Result<UnixStream> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--soulseek-session")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(stream) = open(path)? {
            return Ok(stream);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Cannot start Soulseek session",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn exchange<T: DeserializeOwned>(
    stream: &mut UnixStream,
    request: Request,
) -> Result<T, SoulseekError> {
    send(stream, &request).map_err(io_error)?;
    receive::<Result<T, SoulseekError>>(stream).map_err(io_error)?
}

fn io_error(e: io::Error) -> SoulseekError {
    SoulseekError::Io(format!("Soulseek session: {e}"))
}

pub fn stop() -> Result<bool, SoulseekError> {
    stop_at(&socket_path().map_err(io_error)?)
}

fn stop_at(path: &Path) -> Result<bool, SoulseekError> {
    let Some(mut stream) = open(path).map_err(io_error)? else {
        return Ok(false);
    };
    exchange::<()>(&mut stream, Request::Stop)?;
    Ok(true)
}

#[derive(Default)]
struct Connection {
    stream: Option<UnixStream>,
    online: bool,
}

impl Connection {
    fn attach(&mut self, path: &Path, create: bool) -> Result<Option<String>, SoulseekError> {
        let mut stream = match open(path).map_err(io_error)? {
            Some(stream) => stream,
            None if create => start(path).map_err(io_error)?,
            None => return Ok(None),
        };
        let username: Option<String> = exchange(&mut stream, Request::Attach)?;
        self.online = username.is_some();
        self.stream = Some(stream);
        Ok(username)
    }

    fn request<T: DeserializeOwned>(&mut self, request: Request) -> Result<T, SoulseekError> {
        let stream = self
            .stream
            .as_mut()
            .ok_or_else(|| SoulseekError::NotConnected("No native Soulseek session".into()))?;
        match send(stream, &request).and_then(|()| receive(stream)) {
            Ok(result) => result,
            Err(e) => {
                self.online = false;
                self.stream = None;
                Err(io_error(e))
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Session {
    connection: Arc<Mutex<Connection>>,
    online: Arc<AtomicBool>,
    port: AtomicU16,
    limit: AtomicU32,
}

impl Session {
    fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Connection) -> Result<T, SoulseekError> + Send + 'static,
    ) -> BoxFuture<'_, Result<T, SoulseekError>> {
        let connection = self.connection.clone();
        let online = self.online.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let mut connection = connection.lock().unwrap();
                let result = operation(&mut connection);
                online.store(connection.online, Ordering::SeqCst);
                result
            })
            .await
            .map_err(|e| SoulseekError::Other(e.to_string()))?
        })
    }

    fn call<T: DeserializeOwned + Send + 'static>(
        &self,
        request: Request,
    ) -> BoxFuture<'_, Result<T, SoulseekError>> {
        self.run(move |connection| connection.request(request))
    }
}

impl SoulseekBackend for Session {
    fn kind(&self) -> SoulseekBackendKind {
        SoulseekBackendKind::Native
    }

    fn is_online(&self) -> bool {
        self.online.load(Ordering::SeqCst)
    }

    fn can_keep_sharing(&self) -> bool {
        self.is_online()
    }

    fn resume(&self) -> BoxFuture<'_, Result<Option<String>, SoulseekError>> {
        self.run(|connection| {
            if connection.stream.is_some() {
                return Ok(None);
            }
            connection.attach(&socket_path().map_err(io_error)?, false)
        })
    }

    fn keep_sharing(&self) -> BoxFuture<'_, Result<(), SoulseekError>> {
        self.run(|connection| {
            connection.request::<()>(Request::Detach)?;
            *connection = Connection::default();
            Ok(())
        })
    }

    fn connect_and_verify<'a>(
        &'a self,
        username: &'a str,
        password: &'a str,
        policy: SharePolicy,
        progress: ProgressCallback,
    ) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let username = username.to_owned();
        let password = password.to_owned();
        let port = self.port.load(Ordering::SeqCst);
        let limit = self.limit.load(Ordering::SeqCst);
        self.run(move |connection| {
            if connection.stream.is_none()
                && connection
                    .attach(&socket_path().map_err(io_error)?, true)?
                    .is_some()
            {
                let _ = connection.request::<()>(Request::Detach);
                *connection = Connection::default();
                return Err(SoulseekError::Other(
                    "Soulseek already connected. Reopen Orchestria to resume.".into(),
                ));
            }
            progress(format!("Connecting to Soulseek as '{username}'..."));
            let result = connection.request(Request::Connect {
                username,
                password,
                policy,
                port,
                limit,
            });
            connection.online = result.is_ok();
            result
        })
    }

    fn disconnect(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _ = self
                .run(|connection| {
                    if connection.stream.is_some() {
                        let _ = connection.request::<()>(Request::Stop);
                    }
                    *connection = Connection::default();
                    Ok(())
                })
                .await;
        })
    }

    fn check_server_health(&self) -> BoxFuture<'_, Result<SlskdServerStatus, SoulseekError>> {
        self.run(|connection| {
            if connection.stream.is_none() {
                return Ok(SlskdServerStatus {
                    address: None,
                    ip_end_point: None,
                    state: Some("Disconnected".into()),
                    is_connected: false,
                    is_connecting: false,
                    is_logged_in: false,
                    is_logging_in: false,
                });
            }
            let result: Result<SlskdServerStatus, _> = connection.request(Request::Health);
            connection.online = result.as_ref().is_ok_and(|status| status.is_logged_in);
            result
        })
    }

    fn check_login_status(&self) -> BoxFuture<'_, Result<SoulseekLoginStatus, SoulseekError>> {
        self.run(|connection| {
            if connection.stream.is_none() {
                return Ok(SoulseekLoginStatus::Offline);
            }
            let result: Result<SoulseekLoginStatus, _> = connection.request(Request::LoginStatus);
            connection.online = result.as_ref().is_ok_and(SoulseekLoginStatus::is_valid);
            result
        })
    }

    fn start_search(&self, query: &str) -> BoxFuture<'_, Result<String, SoulseekError>> {
        self.call(Request::Search(query.into()))
    }

    fn get_search_results(
        &self,
        id: &str,
    ) -> BoxFuture<'_, Result<Vec<SlskdFileResult>, SoulseekError>> {
        self.call(Request::Results(id.into()))
    }

    fn delete_search(&self, id: &str) -> BoxFuture<'_, Result<(), SoulseekError>> {
        self.call(Request::Delete(id.into()))
    }

    fn queue_download(
        &self,
        username: &str,
        filename: &str,
        size: u64,
    ) -> BoxFuture<'_, Result<(), SoulseekError>> {
        self.call(Request::Download(username.into(), filename.into(), size))
    }

    fn cancel_download(
        &self,
        username: &str,
        filename: &str,
    ) -> BoxFuture<'_, Result<(), SoulseekError>> {
        self.call(Request::Cancel(username.into(), filename.into()))
    }

    fn get_active_transfers(&self) -> BoxFuture<'_, Result<Vec<SlskdTransferFile>, SoulseekError>> {
        self.call(Request::Transfers)
    }

    fn get_downloads_dir(&self) -> BoxFuture<'_, Result<String, SoulseekError>> {
        self.call(Request::DownloadsDir)
    }

    fn set_preferred_port(&self, port: u16) {
        self.port.store(port, Ordering::SeqCst);
    }

    fn set_upload_limit(&self, limit: u32) -> BoxFuture<'_, Result<(), SoulseekError>> {
        self.limit.store(limit, Ordering::SeqCst);
        self.run(move |connection| {
            if connection.stream.is_some() {
                connection.request(Request::Limit(limit))
            } else {
                Ok(())
            }
        })
    }

    fn sharing_snapshot(
        &self,
        preview: bool,
    ) -> BoxFuture<'_, Result<SharingSnapshot, SoulseekError>> {
        self.run(move |connection| {
            if connection.stream.is_none() {
                return Ok(SharingSnapshot::default());
            }
            let snapshot: SharingSnapshot = connection.request(Request::Snapshot(preview))?;
            connection.online = snapshot.online || snapshot.effective.is_some();
            Ok(snapshot)
        })
    }

    fn trigger_shares_scan(&self) -> BoxFuture<'_, Result<(), SoulseekError>> {
        self.call(Request::Scan)
    }

    fn set_share_policy(&self, policy: SharePolicy) -> BoxFuture<'_, Result<(), SoulseekError>> {
        self.run(move |connection| {
            if connection.stream.is_some() {
                connection.request(Request::Policy(policy))
            } else {
                Ok(())
            }
        })
    }
}

async fn serve_request(
    backend: &NativeSoulseekBackend,
    username: &mut Option<String>,
    stream: &mut UnixStream,
    request: Request,
) -> io::Result<()> {
    match request {
        Request::Connect {
            username: user,
            password,
            policy,
            port,
            limit,
        } => {
            backend.set_preferred_port(port);
            let result = match backend.set_upload_limit(limit).await {
                Ok(()) => {
                    backend
                        .connect_and_verify(&user, &password, policy, Arc::new(|_| {}))
                        .await
                }
                Err(e) => Err(e),
            };
            *username = result.is_ok().then_some(user);
            send(stream, &result)
        }
        Request::Health => send(stream, &backend.check_server_health().await),
        Request::LoginStatus => send(stream, &backend.check_login_status().await),
        Request::Search(query) => send(stream, &backend.start_search(&query).await),
        Request::Results(id) => send(stream, &backend.get_search_results(&id).await),
        Request::Delete(id) => send(stream, &backend.delete_search(&id).await),
        Request::Download(user, path, size) => {
            send(stream, &backend.queue_download(&user, &path, size).await)
        }
        Request::Cancel(user, path) => send(stream, &backend.cancel_download(&user, &path).await),
        Request::Transfers => send(stream, &backend.get_active_transfers().await),
        Request::DownloadsDir => send(stream, &backend.get_downloads_dir().await),
        Request::Snapshot(preview) => send(stream, &backend.sharing_snapshot(preview).await),
        Request::Policy(policy) => send(stream, &backend.set_share_policy(policy).await),
        Request::Limit(limit) => send(stream, &backend.set_upload_limit(limit).await),
        Request::Scan => send(stream, &backend.trigger_shares_scan().await),
        Request::Attach | Request::Detach | Request::Stop => {
            Err(io::ErrorKind::InvalidInput.into())
        }
    }
}

/// Wait for either a new UI or a command from the current owner. A dropped
/// control connection is also readable, so a crashed UI cannot leave a share up.
fn ready(listener: &UnixListener, owner: Option<&UnixStream>) -> io::Result<(bool, bool)> {
    use std::os::fd::AsRawFd;
    let mut fds = [
        libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: owner.map_or(-1, AsRawFd::as_raw_fd),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // SAFETY: both descriptors remain borrowed throughout poll and the array has two entries.
    if unsafe { libc::poll(fds.as_mut_ptr(), 2, 1000) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok((fds[0].revents != 0, fds[1].revents != 0))
}

fn saved_account(ini: &Path, username: &str) -> bool {
    fs::read_to_string(ini)
        .ok()
        .and_then(|text| NicotineConfig::parse_ini_content(&text))
        .is_some_and(|config| {
            config.username.eq_ignore_ascii_case(username) && config.password.is_some()
        })
        && NicotineConfig::load_share_policy_from(ini).is_polite()
}

async fn serve(
    listener: &UnixListener,
    backend: &NativeSoulseekBackend,
    ini: &Path,
) -> io::Result<Option<UnixStream>> {
    let mut owner = None;
    let mut username: Option<String> = None;
    let started = Instant::now();
    loop {
        let (incoming, command) = ready(listener, owner.as_ref())?;
        if command {
            let stream = owner.as_mut().unwrap();
            match receive(stream)? {
                Request::Stop => return Ok(owner),
                Request::Detach => {
                    let snapshot = backend.sharing_snapshot(false).await;
                    let result = match snapshot {
                        _ if !username
                            .as_deref()
                            .is_some_and(|user| saved_account(ini, user)) =>
                        {
                            Err(SoulseekError::Other(
                                "Save the active Soulseek account before leaving sharing online"
                                    .into(),
                            ))
                        }
                        Ok(report)
                            if report
                                .effective
                                .as_ref()
                                .is_some_and(SharePolicy::is_polite) =>
                        {
                            backend.prepare_background().await
                        }
                        _ => Err(SoulseekError::NotConnected("No active share".into())),
                    };
                    send(stream, &result)?;
                    if result.is_ok() {
                        owner = None;
                    }
                }
                request => serve_request(backend, &mut username, stream, request).await?,
            }
        }
        if incoming {
            let (mut stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            stream.set_write_timeout(Some(TIMEOUT))?;
            let Ok(request) = receive::<Request>(&mut stream) else {
                continue;
            };
            if owner.is_some() {
                let _ = send(
                    &mut stream,
                    &Err::<(), _>(SoulseekError::Other(
                        "Soulseek is in use by another Orchestria window".into(),
                    )),
                );
                continue;
            }
            match request {
                Request::Stop => return Ok(Some(stream)),
                Request::Attach => {
                    if send(&mut stream, &Ok::<_, SoulseekError>(&username)).is_ok() {
                        let _ = stream.set_read_timeout(Some(TIMEOUT));
                        owner = Some(stream);
                    }
                }
                _ => {}
            }
        }
        if owner.is_none() {
            if let Some(user) = &username {
                if !saved_account(ini, user)
                    || !backend
                        .check_login_status()
                        .await
                        .is_ok_and(|s| s.is_valid())
                {
                    return Ok(None);
                }
            } else if started.elapsed() >= Duration::from_secs(5) {
                return Ok(None);
            }
        }
    }
}

async fn run_at(path: &Path, ini: &Path, backend: NativeSoulseekBackend) -> io::Result<()> {
    // Only the lock holder may replace a stale socket, including during a
    // simultaneous launch. Keep the lock until the previous login has ended.
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path.with_extension("lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        other => other?,
    }
    let listener = UnixListener::bind(path)?;
    let result = serve(&listener, &backend, ini).await;
    backend.disconnect().await;
    drop(listener);
    fs::remove_file(path)?;
    drop(lock);
    if let Some(mut stream) = result? {
        send(&mut stream, &Ok::<_, SoulseekError>(()))?;
    }
    Ok(())
}

pub async fn run_helper() -> io::Result<()> {
    run_at(
        &socket_path()?,
        &NicotineConfig::orchestria_ini_path(),
        NativeSoulseekBackend::default(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use soulseek_rs::message::{server::MessageFactory, Message};
    use soulseek_rs::{ConnectionType, PeerAddress};
    use std::net::{TcpListener, TcpStream};

    fn frame(stream: &mut TcpStream) -> Message {
        let mut length = [0; 4];
        stream.read_exact(&mut length).unwrap();
        let mut data = vec![0; u32::from_le_bytes(length) as usize + 4];
        data[..4].copy_from_slice(&length);
        stream.read_exact(&mut data[4..]).unwrap();
        let mut message = Message::new_with_data(data);
        message.set_pointer(8);
        message
    }

    fn peer(port: u16) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        stream
    }

    async fn attach(path: &Path) -> (Session, Option<String>) {
        let session = Session::default();
        let path = path.to_owned();
        let user = session
            .run(move |connection| connection.attach(&path, false))
            .await
            .unwrap();
        (session, user)
    }

    #[tokio::test]
    async fn soulseek_upload_survives_ui_close_and_reattach() {
        let root = std::env::temp_dir().join(format!("orch-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let music = root.join("Music");
        fs::create_dir_all(&music).unwrap();
        let content = vec![23; 128 * 1024];
        fs::write(music.join("test.flac"), &content).unwrap();
        let path = root.join("control");
        let ini = root.join("soulseek.ini");
        fs::write(
            &ini,
            "[server]\nlogin = owner\npassw = pw\n[orchestria]\nshare_policy = polite\n",
        )
        .unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut backend = NativeSoulseekBackend::new(root.join("downloads"));
        backend.server_address = Some(PeerAddress::new(
            "127.0.0.1".into(),
            server.local_addr().unwrap().port(),
        ));
        let server_thread = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            assert_eq!(frame(&mut socket).get_message_code(), 1);
            socket
                .write_all(
                    &Message::new()
                        .write_int32(1)
                        .write_bool(true)
                        .write_string("welcome")
                        .get_buffer(),
                )
                .unwrap();
            loop {
                let mut msg = frame(&mut socket);
                if msg.get_message_code() == 3 {
                    let peer = msg.read_string();
                    socket
                        .write_all(
                            &Message::new()
                                .write_int32(3)
                                .write_string(&peer)
                                .write_int32(0x7f000001)
                                .write_int32(0)
                                .write_int32(0)
                                .write_int32(0)
                                .get_buffer(),
                        )
                        .unwrap();
                } else if msg.get_message_code() == 18 {
                    let token = msg.read_int32();
                    return (socket, token);
                }
            }
        });
        let socket_path = path.clone();
        let helper = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(run_at(&socket_path, &ini, backend))
                .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !path.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let (ui, user) = attach(&path).await;
        assert_eq!(user, None);
        ui.set_preferred_port(0);
        ui.set_upload_limit(64).await.unwrap();
        ui.connect_and_verify(
            "owner",
            "pw",
            SharePolicy::Polite {
                dir: music,
                max_slots: 2,
                max_kbps: 0,
            },
            Arc::new(|_| {}),
        )
        .await
        .unwrap();
        let report = ui.sharing_snapshot(true).await.unwrap();
        assert_eq!(report.upload_kib_per_sec, Some(64));
        let port = report.port.unwrap();
        assert!(stop_at(&path).is_err());
        let mut other = Connection::default();
        assert!(other.attach(&path, false).is_err());
        let mut control = peer(port);
        control
            .write_all(
                &MessageFactory::build_peer_init_message("peer", ConnectionType::P, 1).get_buffer(),
            )
            .unwrap();
        control
            .write_all(&MessageFactory::build_queue_upload_message(r"Music\test.flac").get_buffer())
            .unwrap();
        let mut offer = frame(&mut control);
        assert_eq!(offer.get_message_code(), 40);
        assert_eq!(offer.read_int32(), 1);
        let token = offer.read_int32();
        control
            .write_all(
                &Message::new()
                    .write_int32(41)
                    .write_int32(token)
                    .write_bool(true)
                    .get_buffer(),
            )
            .unwrap();
        let (server_socket, broker_token) = server_thread.join().unwrap();
        let mut transfer = peer(port);
        transfer
            .write_all(&MessageFactory::build_pierce_firewall_message(broker_token).get_buffer())
            .unwrap();
        let mut transfer_token = [0; 4];
        transfer.read_exact(&mut transfer_token).unwrap();
        assert_eq!(u32::from_le_bytes(transfer_token), token);
        transfer.write_all(&0u64.to_le_bytes()).unwrap();
        let mut received = vec![0; 4096];
        transfer.read_exact(&mut received).unwrap();
        ui.keep_sharing().await.unwrap();
        drop(ui);
        let (ui, user) = attach(&path).await;
        assert_eq!(user.as_deref(), Some("owner"));
        let report = ui.sharing_snapshot(false).await.unwrap();
        assert_eq!(report.port, Some(port));
        assert_eq!(report.occupied, 1);
        ui.set_upload_limit(128).await.unwrap();
        assert_eq!(
            ui.sharing_snapshot(false).await.unwrap().upload_kib_per_sec,
            Some(128)
        );
        transfer.read_to_end(&mut received).unwrap();
        assert_eq!(received, content);
        ui.keep_sharing().await.unwrap();
        drop(ui);
        assert!(stop_at(&path).unwrap());
        assert!(!stop_at(&path).unwrap());
        helper.join().unwrap();
        drop(server_socket);
        assert!(!path.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
