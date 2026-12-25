use std::{path::PathBuf, sync::atomic::AtomicU32};

use hyper::{Method, body::Bytes};
use tokio::sync::watch;

use super::*;
use crate::net::http::refusal;

struct Client {
    environment: Environment,
    http: Http,
    store: Arc<MemoryStore>,
    paired: Paired,
    net: Net,
}

async fn client(server: &Server) -> Client {
    let (net, store) = (Net::new(Handle::current()), Arc::new(MemoryStore::default()));
    let paired = server.pair(&net, &store).await;
    let routes = vec![paired.route.clone()];
    let environment = net.connect(&paired.environment_id, routes.clone(), None, store.clone());
    ready(&environment).await;
    let http = net.http(&environment, routes, store.clone());
    Client { environment, http, store, paired, net }
}

impl Client {
    /// Returns the attachment's id and its upload address.
    async fn upload_address(&self, size: usize) -> (String, String) {
        let input = json!({"type": "file", "name": "data.bin", "mimeType": "application/octet-stream", "sizeBytes": size});
        let input = serde_json::from_value(input).unwrap();
        let made = self.environment.call::<methods::AttachmentsCreateUploadUrl>(&input).await.unwrap();
        (made.attachment_id, made.relative_url)
    }

    async fn asset_address(&self, attachment: &str) -> String {
        let input = json!({"resource": {"_tag": "attachment", "attachmentId": attachment, "disposition": "attachment"}});
        let input = serde_json::from_value(input).unwrap();
        self.environment.call::<methods::AssetsCreateUrl>(&input).await.unwrap().relative_url
    }
}

struct TemporaryFile(PathBuf);

impl TemporaryFile {
    fn new(content: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("rs3-transfer-{}", uuid::Uuid::new_v4()));
        std::fs::write(&path, content).unwrap();
        Self(path)
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn noise(length: usize) -> Vec<u8> {
    let mut random = fastrand::Rng::with_seed(length as u64);
    (0..length).map(|_| random.u8(..)).collect()
}

async fn wait_until(what: &str, limit: u64, done: impl Fn() -> bool) {
    let waiting = async {
        while !done() {
            sleep(Duration::from_millis(2)).await;
        }
    };
    timeout(Duration::from_secs(limit), waiting).await.unwrap_or_else(|_| panic!("not {what} within {limit}s"));
}

#[tokio::test]
async fn an_upload_outlives_the_socket_and_even_the_server() {
    let Some(mut server) = Server::start().await else { return };
    let client = client(&server).await;
    let content = noise(48 * 1024 * 1024);
    let file = TemporaryFile::new(&content);

    // Whether the server is only frozen, or killed with half of the file.
    for killed in [false, true] {
        let (attachment, address) = client.upload_address(content.len()).await;
        let (http, path) = (client.http.clone(), file.0.clone());
        let progress = watch::Sender::new(0);
        let sent = progress.clone();
        let upload = tokio::spawn(async move {
            http.upload(&address, "application/octet-stream", Upload::File(path), sent).await
        });
        wait_until("sending", 10, || *progress.borrow() > 1024 * 1024).await;
        if killed {
            let before = *progress.borrow();
            server.restart().await;
            assert!(!upload.is_finished(), "sent {before} bytes before the kill");
        } else {
            server.signal("-STOP").await;
            client.environment.wake(Wake::NetworkChanged);
            reaches(&client.environment, "lost", 30, |state| !matches!(state, State::Ready { .. })).await;
            eprintln!("socket lost after {} of {} bytes", *progress.borrow(), content.len());
            assert!(!upload.is_finished());
            server.signal("-CONT").await;
        }
        upload.await.unwrap().unwrap();
        assert_eq!(*progress.borrow(), content.len() as u64);
        ready(&client.environment).await;
        let address = client.asset_address(&attachment).await;
        let fetched = client.http.fetch(&address, content.len()).await.unwrap();
        assert!(fetched.body == content, "killed: {killed}");
    }
    server.stop().await;
}

#[tokio::test]
async fn assets_arrive_whole_and_refusals_say_why() {
    let Some(server) = Server::start().await else { return };
    let client = client(&server).await;
    let content = noise(3_000_000);
    let bytes = || Upload::Bytes(Bytes::from(content.clone()));
    let progress = || watch::Sender::new(0);

    let (attachment, address) = client.upload_address(content.len()).await;
    let short = Upload::Bytes(Bytes::from_static(b"short"));
    let refused = client.http.upload(&address, "application/octet-stream", short, progress()).await;
    assert!(matches!(&refused, Err(HttpError::Refused { status: 400, detail }) if detail.contains("Content-Length")));
    client.http.upload(&address, "application/octet-stream", bytes(), progress()).await.unwrap();
    // The answer to the first copy may have been lost.
    client.http.upload(&address, "application/octet-stream", bytes(), progress()).await.unwrap();

    let asset = client.asset_address(&attachment).await;
    assert!(matches!(client.http.fetch(&asset, 1000).await, Err(HttpError::TooLarge)));
    let target = TemporaryFile::new(b"previous");
    let received = progress();
    client.http.download(&asset, &target.0, received.clone()).await.unwrap();
    assert_eq!(std::fs::read(&target.0).unwrap(), content);
    assert_eq!(*received.borrow(), content.len() as u64);

    let forged = "/api/assets/forged/file.bin";
    assert_eq!(client.http.download(forged, &target.0, progress()).await, Err(HttpError::NotFound));
    assert_eq!(std::fs::read(&target.0).unwrap(), content);
    let upload = client.http.upload("/api/attachments/upload/forged", "a/b", bytes(), progress()).await;
    assert_eq!(upload, Err(HttpError::NotFound));
    for elsewhere in ["//example.invalid/api/assets/a/b", "http://127.0.0.1:1/api/assets/a/b", "/api/assets/../auth/session"] {
        assert!(matches!(client.http.fetch(elsewhere, 1000).await, Err(HttpError::Failed(Failure::Server(_)))));
    }
    server.stop().await;
}

#[tokio::test]
async fn reads_threads_and_reuses_a_media_ticket() {
    let Some(server) = Server::start().await else { return };
    let client = client(&server).await;
    let thread = thread_id("Bench long");
    let snapshot = client.http.thread_snapshot(&thread, true, true).await.unwrap().unwrap();
    assert_eq!(snapshot.projection.thread.id, thread);
    assert!(snapshot.event_log_id.is_some());
    let cursor = snapshot.history_cursor.expect("a long thread is windowed");
    let query = [("cursor", cursor.as_str()), ("deferWork", "1"), ("dedupeBodies", "1"), ("compactIds", "1")];
    let page = client.http.thread_history(&thread, &query).await.unwrap().unwrap();
    assert!(!page.items.is_empty());
    assert!(client.http.thread_snapshot("no-such-thread", true, true).await.unwrap().is_none());

    let (first, second) = (client.http.media_ticket(), client.http.media_ticket());
    let (first, second) = tokio::try_join!(first, second).unwrap();
    assert_eq!(first.ticket, second.ticket);
    let left = first.expires_at.duration_since(SystemTime::now()).unwrap();
    assert!((Duration::from_secs(60)..Duration::from_secs(3600)).contains(&left), "{left:?}");
    let tunnel = |ticket: String| {
        let (net, address) = (client.net.clone(), first.address.clone());
        async move {
            let url = format!("{address}api/preview/tunnel?port=1&wsTicket={ticket}").parse().unwrap();
            let headers = [
                ("connection", "Upgrade"),
                ("upgrade", "websocket"),
                ("sec-websocket-version", "13"),
                ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ];
            net.request(Method::GET, &url, &headers, None, Duration::from_secs(10)).await.unwrap()
        }
    };
    assert_eq!(tunnel("forged".into()).await.status.as_u16(), 401);
    let let_in = tunnel(first.ticket.clone()).await;
    // The server let the ticket in and then found nothing on that port, or the tunnel turned off.
    assert!(!matches!(refusal(let_in.status, &let_in.body), Failure::SignIn(_)), "{}", let_in.status);
    server.stop().await;
}

#[tokio::test]
async fn a_refused_request_leaves_the_socket_alone() {
    let Some(server) = Server::start().await else { return };
    let client = client(&server).await;
    let thread = thread_id("Bench long");
    let id = client.paired.route.credential();
    let good = client.store.load(id).unwrap().unwrap();
    let mut state = client.environment.state();
    state.mark_unchanged();

    let forged = Credential { token: "forged.token".into(), key: None, ..good.clone() };
    client.store.save(id, &forged).unwrap();
    let refused = client.http.thread_snapshot(&thread, true, true).await;
    assert_eq!(refused.unwrap_err(), Failure::SignIn(SignIn::Rejected));
    client.environment.call::<methods::ServerProbe>(&rs3_wire::Empty {}).await.unwrap();
    assert!(!state.has_changed().unwrap());
    client.store.save(id, &good).unwrap();
    client.http.thread_snapshot(&thread, true, true).await.unwrap().unwrap();
    server.stop().await;
}

#[tokio::test]
async fn a_rejected_token_is_renewed_once() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/", listener.local_addr().unwrap());
    let renewals = Arc::new(AtomicU32::new(0));
    let count = renewals.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 16 * 1024];
            let length = socket.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..length]).into_owned();
            let (status, body) = if request.starts_with("POST /oauth/token") {
                let number = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                (200, format!(r#"{{"access_token":"renewed-{number}","expires_in":3600}}"#))
            } else if request.contains("DPoP renewed-0") {
                (200, r#"{"ticket":"good","expiresAt":"2100-01-01T00:00:00.000Z"}"#.into())
            } else {
                let refusal = r#"{"code":"auth_invalid","credentialFailureReason":"session_expired"}"#;
                (401, refusal.to_owned())
            };
            let reply = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n\r\n{body}", body.len());
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let net = Net::new(Handle::current());
    let store = Arc::new(MemoryStore::default());
    let key = crate::net::auth::new_key().unwrap();
    let credential =
        Credential { token: "early".into(), paired_at: address.clone(), key: Some(key), expires_at_ms: u64::MAX };
    store.save("id", &credential).unwrap();
    let route = Route::new(&address, "id").unwrap();
    let (state, view) = watch::channel(State::Ready { address: address.clone() });
    let http = Http::for_state(&net, view, vec![route.clone()], store.clone());
    assert_eq!(http.media_ticket().await.unwrap().ticket, "good");
    assert_eq!(renewals.load(std::sync::atomic::Ordering::SeqCst), 1);

    // The second refusal in a row is the answer.
    store.save("id", &credential).unwrap();
    assert_eq!(
        Http::for_state(&net, state.subscribe(), vec![route], store).media_ticket().await.unwrap_err(),
        Failure::SignIn(SignIn::Expired)
    );
    assert_eq!(renewals.load(std::sync::atomic::Ordering::SeqCst), 2);
}
