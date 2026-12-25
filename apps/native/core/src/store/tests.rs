use std::{
    fs,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde_json::{Value, json};

use super::{
    files::JsonFile,
    vault::{Vault, VaultError},
    *,
};

pub(super) struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        let folder = env::temp_dir().join(format!("rs3-store-{}", uuid::Uuid::new_v4()));
        files::create_private_dir(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn credential(token: &str) -> Credential {
    serde_json::from_value(json!({"token": token, "paired_at": "http://127.0.0.1:1/", "key": null, "expires_at_ms": 0}))
        .unwrap()
}

pub(super) fn token(found: Result<Option<Credential>, String>) -> Option<String> {
    let credential = serde_json::to_value(found.unwrap()?).unwrap();
    Some(credential["token"].as_str().unwrap().into())
}

fn paired(id: &str, address: &str) -> Paired {
    let route = Route::new(address, format!("{id}@{address}")).unwrap();
    Paired { environment_id: id.into(), label: id.into(), route }
}

/// A keyring in memory that can misbehave. It survives a [`Credentials`], as the real one does.
#[derive(Clone, Default)]
struct FakeVault(Arc<Fake>);

#[derive(Default)]
struct Fake {
    entries: Mutex<std::collections::HashMap<String, Vec<u8>>>,
    locked: AtomicBool,
    /// What a prompt leads to.
    user_unlocks: AtomicBool,
    prompts: AtomicU32,
    missing: AtomicBool,
    /// Held by a test to keep every call from returning.
    hang: Mutex<()>,
}

impl FakeVault {
    fn enter(&self, ask: &dyn Fn() -> bool) -> Result<(), VaultError> {
        drop(self.0.hang.lock());
        if self.0.missing.load(Ordering::SeqCst) {
            return Err(VaultError::Missing("no keyring".into()));
        }
        if self.0.locked.load(Ordering::SeqCst) {
            if !ask() {
                return Err(VaultError::Locked);
            }
            self.0.prompts.fetch_add(1, Ordering::SeqCst);
            if !self.0.user_unlocks.load(Ordering::SeqCst) {
                return Err(VaultError::Locked);
            }
            self.0.locked.store(false, Ordering::SeqCst);
        }
        Ok(())
    }

    fn open(&self) -> Credentials {
        Credentials::with_vault(Box::new(self.clone()), Duration::from_millis(200))
    }
}

impl Vault for FakeVault {
    fn load(&self, id: &str, ask: &dyn Fn() -> bool) -> Result<Option<Vec<u8>>, VaultError> {
        self.enter(ask)?;
        Ok(self.0.entries.lock().unwrap().get(id).cloned())
    }
    fn save(&self, id: &str, secret: &[u8], ask: &dyn Fn() -> bool) -> Result<(), VaultError> {
        self.enter(ask)?;
        self.0.entries.lock().unwrap().insert(id.into(), secret.into());
        Ok(())
    }
    fn remove(&self, id: &str, ask: &dyn Fn() -> bool) -> Result<(), VaultError> {
        self.enter(ask)?;
        self.0.entries.lock().unwrap().remove(id);
        Ok(())
    }
}

pub(super) fn until(credentials: &Credentials, what: impl Fn(&Keeping) -> bool) -> Keeping {
    let started = Instant::now();
    loop {
        let keeping = credentials.keeping().borrow().clone();
        if what(&keeping) {
            return keeping;
        }
        assert!(started.elapsed() < Duration::from_secs(40), "still {keeping:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_keyring_that_hangs_delays_nobody_and_gets_the_sign_in_once_it_answers() {
    let vault = FakeVault::default();
    vault.open().save("known", &credential("old")).unwrap();
    let hang = vault.0.hang.lock().unwrap();
    let started = Instant::now();
    let credentials = vault.open();
    assert!(started.elapsed() < Duration::from_millis(50));

    assert!(credentials.load("known").is_err());
    assert_eq!(*credentials.keeping().borrow(), Keeping::NotAnswering);
    let stuck = Instant::now();
    credentials.save("new", &credential("fresh")).unwrap();
    assert_eq!(token(credentials.load("new")).as_deref(), Some("fresh"));
    assert!(credentials.remove("known").is_err());
    assert!(stuck.elapsed() < Duration::from_millis(50));
    assert!(!vault.0.entries.lock().unwrap().contains_key("new"));

    drop(hang);
    until(&credentials, |keeping| *keeping == Keeping::Saved);
    assert_eq!(vault.0.entries.lock().unwrap().keys().collect::<Vec<_>>(), ["new"]);
}

#[test]
fn a_dismissed_prompt_returns_only_when_the_user_asks() {
    let vault = FakeVault::default();
    vault.open().save("known", &credential("old")).unwrap();
    vault.0.locked.store(true, Ordering::SeqCst);
    let credentials = vault.open();
    until(&credentials, |keeping| *keeping == Keeping::Locked);
    assert_eq!(vault.0.prompts.load(Ordering::SeqCst), 0);

    for _ in 0..3 {
        assert!(credentials.load("known").is_err());
    }
    credentials.save("new", &credential("fresh")).unwrap();
    assert_eq!(vault.0.prompts.load(Ordering::SeqCst), 1);

    vault.0.user_unlocks.store(true, Ordering::SeqCst);
    credentials.unlock();
    until(&credentials, |keeping| *keeping == Keeping::Saved);
    assert_eq!(token(credentials.load("known")).as_deref(), Some("old"));
    assert!(vault.0.entries.lock().unwrap().contains_key("new"));
}

#[test]
fn without_a_keyring_sign_ins_last_for_the_session_and_reach_no_file() {
    let (folder, vault) = (Folder::new(), FakeVault::default());
    vault.0.missing.store(true, Ordering::SeqCst);
    let store = Store::at(&folder.0, &folder.0, vault.open());
    store.credentials.save("id", &credential("secret-token")).unwrap();
    store.connections.add(&paired("a", "http://10.0.0.1:1")).unwrap();
    assert_eq!(token(store.credentials.load("id")).as_deref(), Some("secret-token"));
    until(&store.credentials, |keeping| *keeping == Keeping::SessionOnly("no keyring".into()));
    for file in fs::read_dir(&folder.0).unwrap() {
        assert!(!fs::read_to_string(file.unwrap().path()).unwrap().contains("secret-token"));
    }
    assert_eq!(token(vault.open().load("id")), None);
}

#[test]
fn removing_an_environment_removes_its_credential_and_copies_even_if_the_keyring_is_locked() {
    let (folder, vault) = (Folder::new(), FakeVault::default());
    let store = Store::at(&folder.0, &folder.0, vault.open());
    let cursor = Cursor { sequence: 1, event_log: None };
    for id in ["a", "b"] {
        let paired = paired(id, "http://10.0.0.1:1");
        store.credentials.save(paired.route.credential(), &credential(id)).unwrap();
        store.connections.add(&paired).unwrap();
        store.cache.save_shell(id, 1, &cursor, b"shell").unwrap();
    }
    vault.0.locked.store(true, Ordering::SeqCst);
    store.remove("a").unwrap();
    store.cache.save_shell("a", 1, &cursor, b"late").unwrap();
    assert_eq!(store.cache.load_shell("a", 1), None);
    assert_eq!(vault.0.entries.lock().unwrap().len(), 2);
    drop(store);

    vault.0.locked.store(false, Ordering::SeqCst);
    let store = Store::at(&folder.0, &folder.0, vault.open());
    // Another running instance saved a copy after the removal.
    store.cache.save_shell("a", 1, &cursor, b"late").unwrap();
    store.tidy().unwrap();
    assert_eq!(vault.0.entries.lock().unwrap().keys().collect::<Vec<_>>(), ["b@http://10.0.0.1:1"]);
    assert_eq!(store.cache.load_shell("a", 1), None);
    assert_eq!(store.cache.load_shell("b", 1).unwrap().body, b"shell");
    assert_eq!(store.connections.unused_credentials().unwrap(), [""; 0]);
}

#[test]
fn a_removed_route_takes_its_credential_and_the_last_route_with_it() {
    let (folder, vault) = (Folder::new(), FakeVault::default());
    let store = Store::at(&folder.0, &folder.0, vault.open());
    let (lan, vpn) = (paired("a", "http://10.0.0.1:1"), paired("a", "http://100.64.0.1:1"));
    for paired in [&lan, &vpn] {
        store.credentials.save(paired.route.credential(), &credential("x")).unwrap();
        store.connections.add(paired).unwrap();
    }
    store.connections.set_last_route("a", vpn.route.address()).unwrap();
    store.set_routes("a", std::slice::from_ref(&lan.route)).unwrap();
    let known = store.connections.list().unwrap().environments;
    assert_eq!((known[0].routes().unwrap(), &known[0].last_route), (vec![lan.route.clone()], &None));
    assert_eq!(vault.0.entries.lock().unwrap().keys().collect::<Vec<_>>(), [lan.route.credential()]);
}

#[test]
fn a_damaged_file_is_kept_and_an_unreadable_one_is_not_replaced() {
    let folder = Folder::new();
    let path = folder.0.join("connections.json");
    let connections = Connections::new(path.clone());
    connections.add(&paired("a", "http://10.0.0.1:1")).unwrap();
    let whole = fs::read(&path).unwrap();
    fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    connections.add(&paired("b", "http://10.0.0.2:1")).unwrap();
    let mut kept = fs::read_dir(&folder.0).unwrap().map(|entry| entry.unwrap().path());
    let kept = kept.find(|path| path.to_string_lossy().contains("damaged")).unwrap();
    assert_eq!(fs::read(kept).unwrap(), whole[..whole.len() / 2]);
    assert_eq!(connections.list().unwrap().environments[0].id, "b");

    fs::write(&path, "[").unwrap();
    assert!(connections.list().unwrap().set_aside.unwrap().exists());

    fs::create_dir(&path).unwrap();
    assert!(connections.list().is_err());
    assert!(connections.add(&paired("c", "http://10.0.0.3:1")).is_err());
    assert!(path.is_dir());
}

/// The helper of the next test. `RS3_STORE_WRITER` names the file and the writer.
#[test]
fn writer_process() {
    let Ok(writer) = env::var("RS3_STORE_WRITER") else { return };
    let (path, name) = writer.rsplit_once('|').unwrap();
    let connections = Connections::new(path.into());
    for index in 0.. {
        connections.add(&paired(&format!("{name}-{index}"), "http://10.0.0.1:1")).unwrap();
        println!("wrote {name}-{index}");
        thread::sleep(Duration::from_millis(3));
    }
}

#[test]
fn processes_killed_while_writing_lose_nothing_they_reported() {
    use std::io::{BufRead, BufReader};
    let folder = Folder::new();
    let path = folder.0.join("connections.json");
    let writers: Vec<_> = ["one", "two", "three"]
        .map(|name| {
            let mut process = std::process::Command::new(env::current_exe().unwrap())
                .args(["--exact", "store::tests::writer_process", "--nocapture"])
                .env("RS3_STORE_WRITER", format!("{}|{name}", path.display()))
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let output = BufReader::new(process.stdout.take().unwrap());
            let reported = thread::spawn(move || {
                let lines = output.lines().map_while(Result::ok);
                lines.filter_map(|line| Some(line.split_once("wrote ")?.1.to_owned())).collect::<Vec<_>>()
            });
            (process, reported)
        })
        .into();
    let mut reported = Vec::new();
    for (index, (mut process, output)) in writers.into_iter().enumerate() {
        thread::sleep(Duration::from_millis(if index == 0 { 1500 } else { 137 }));
        process.kill().unwrap();
        process.wait().unwrap();
        reported.push(output.join().unwrap());
    }
    let known = Connections::new(path).list().unwrap();
    assert!(known.set_aside.is_none());
    let known: Vec<_> = known.environments.into_iter().map(|environment| environment.id).collect();
    eprintln!("writes per process: {:?}", reported.iter().map(Vec::len).collect::<Vec<_>>());
    assert!(reported.iter().all(|ids| !ids.is_empty()));
    assert!(reported.iter().flatten().all(|id| known.contains(id)));
}

#[test]
fn preferences_keep_what_this_version_cannot_read() {
    let folder = Folder::new();
    let path = folder.0.join("preferences.json");
    fs::write(&path, r#"{"theme":"sepia","fontSizeCode":14,"followUpBehavior":"queue","notificationMode":"notifications-and-sound","sendShortcut":"mod-enter-multiline","future":{"a":[1]}}"#).unwrap();
    let file = PreferencesFile::new(path.clone());
    let read = Preferences {
        font_size_code: 14,
        follow_up_behavior: FollowUp::Queue,
        notification_mode: NotificationMode::NotificationsAndSound,
        send_shortcut: SendShortcut::ModEnterMultiline,
        ..Default::default()
    };
    assert_eq!(file.load().unwrap(), read);
    file.update(|preferences| preferences.window_maximized = true).unwrap();
    let written: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(
        written,
        json!({
            "theme": "sepia", "fontSizeCode": 14, "followUpBehavior": "queue", "notificationMode": "notifications-and-sound",
            "sendShortcut": "mod-enter-multiline", "future": {"a": [1]}, "windowMaximized": true
        })
    );
}

#[test]
fn a_cached_copy_is_whole_current_and_never_replaced_by_an_older_one() {
    let folder = Folder::new();
    let cache = Cache::new(folder.0.clone());
    let at = |sequence| Cursor { sequence, event_log: Some("log".into()) };
    cache.save_thread("e", "../t", 1, &at(5), b"five").unwrap();
    cache.save_thread("e", "../t", 1, &at(4), b"four").unwrap();
    assert_eq!(cache.load_thread("e", "../t", 1), Some(Saved { cursor: at(5), body: b"five".into() }));
    assert_eq!(cache.load_thread("e", "../t", 2), None);
    let restored = Cursor { sequence: 1, event_log: Some("another".into()) };
    cache.save_thread("e", "../t", 1, &restored, b"one").unwrap();
    assert_eq!(cache.load_thread("e", "../t", 1).unwrap().body, b"one");

    let path = cache.path("e", Some("../t"));
    let whole = fs::read(&path).unwrap();
    for length in 0..whole.len() {
        fs::write(&path, &whole[..length]).unwrap();
        assert_eq!(cache.load_thread("e", "../t", 1), None, "cut to {length} bytes");
    }
    assert!(!path.exists());

    cache.save_thread("e", "big", 1, &at(1), b"small").unwrap();
    cache.save_thread("e", "big", 1, &at(2), &vec![b'x'; 4 * 1024 * 1024 + 1]).unwrap();
    assert_eq!(cache.load_thread("e", "big", 1), None);
}

#[test]
fn pruning_drops_the_threads_used_longest_ago() {
    let folder = Folder::new();
    let cache = Cache::new(folder.0.clone());
    let cursor = Cursor { sequence: 1, event_log: None };
    let age = |thread: &str, days: u64| {
        let file = fs::File::options().append(true).open(cache.path("e", Some(thread))).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60)).unwrap();
    };
    let noise = |seed: u64| {
        let mut random = fastrand::Rng::with_seed(seed);
        (0..4_000_000).map(|_| random.u8(..)).collect::<Vec<_>>()
    };
    cache.save_thread("e", "expired", 1, &cursor, b"x").unwrap();
    age("expired", 31);
    for index in 0..8 {
        let thread = format!("t{index}");
        cache.save_thread("e", &thread, 1, &cursor, &noise(index)).unwrap();
        age(&thread, 20 - index);
    }
    // Opening the oldest one makes it the most recent.
    assert!(cache.load_thread("e", "t0", 1).is_some());
    cache.save_thread("e", "t8", 1, &cursor, &noise(8)).unwrap();
    let kept: Vec<_> = (0..9).filter(|index| cache.load_thread("e", &format!("t{index}"), 1).is_some()).collect();
    assert_eq!(kept, [0, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(cache.load_thread("e", "expired", 1), None);
}

#[test]
fn the_released_apps_directories_are_refused() {
    let home = dirs::home_dir().unwrap();
    for inside in [".rs3", ".t3/userdata", ".rs3/new/folder", ".config/../.t3"] {
        assert!(refuse_product_data(&home.join(inside)).is_err(), "{inside}");
    }
    assert!(refuse_product_data(&home.join(".rs3-native")).is_ok());
}

#[test]
fn a_lock_held_by_a_hanging_instance_is_reported() {
    let folder = Folder::new();
    let file = Arc::new(JsonFile::new(folder.0.join("x.json")));
    let (entered, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let other = file.clone();
    let holder = thread::spawn(move || {
        other.update(|_: &mut Value| {
            entered.send(()).unwrap();
            let _ = released.recv();
        })
    });
    waiting.recv().unwrap();
    assert_eq!(file.update(|_: &mut Value| ()).unwrap_err().kind(), io::ErrorKind::TimedOut);
    release.send(()).unwrap();
    holder.join().unwrap().unwrap();
}

#[cfg(target_os = "linux")]
mod secret_service {
    //! Against a real GNOME Keyring on a bus of its own, started by `secret_service_test.sh`.
    use std::{
        io::Write,
        process::{Child, Command, Stdio},
    };

    use oo7::dbus::Service;

    use super::*;

    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn python(code: &str) -> Running {
        Running(Command::new("python3").args(["-c", code]).spawn().unwrap())
    }

    /// Unlocks as the login screen does, without a prompt.
    const UNLOCK: &str = r#"
import dbus
service = dbus.SessionBus().get_object("org.freedesktop.secrets", "/org/freedesktop/secrets")
empty = dbus.String("", variant_level=1)
_, session = service.OpenSession("plain", empty, dbus_interface="org.freedesktop.Secret.Service")
secret = (session, dbus.ByteArray(b""), dbus.ByteArray(b"test"), "text/plain")
collection = dbus.ObjectPath("/org/freedesktop/secrets/collection/login")
internal = "org.gnome.keyring.InternalUnsupportedGuiltRiddenInterface"
service.UnlockWithMasterPassword(collection, secret, dbus_interface=internal)
"#;

    fn keyring(folder: &str) -> Running {
        let mut daemon = Command::new("gnome-keyring-daemon")
            .args(["--foreground", "--components=secrets", "--unlock", &format!("--control-directory={folder}/control")])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        daemon.stdin.take().unwrap().write_all(b"test").unwrap();
        Running(daemon)
    }

    fn open() -> Credentials {
        Credentials::open("rs3-native-test", Path::new("/nonexistent"))
    }

    fn opened_as(what: impl Fn(&Keeping) -> bool) -> Credentials {
        let credentials = open();
        until(&credentials, what);
        credentials
    }

    #[test]
    fn a_real_keyring_that_locks_dies_and_hangs() {
        let Ok(folder) = env::var("RS3_TEST_SECRET_SERVICE") else {
            eprintln!("skipped: run secret_service_test.sh");
            return;
        };
        assert!(env::var("DBUS_SESSION_BUS_ADDRESS").unwrap().contains(&folder), "not the private bus");
        opened_as(|keeping| matches!(keeping, Keeping::SessionOnly(_)));

        let daemon = keyring(&folder);
        let started = Instant::now();
        while until(&open(), |keeping| *keeping != Keeping::Checking) != Keeping::Saved {
            assert!(started.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(100));
        }
        let long = "t".repeat(20_000);
        let credentials = opened_as(|keeping| *keeping == Keeping::Saved);
        credentials.save("env@http://a", &credential("first")).unwrap();
        credentials.save("env@http://a", &credential(&long)).unwrap();
        credentials.save("env@http://b", &credential("other")).unwrap();
        let again = open();
        assert_eq!(token(again.load("env@http://a")), Some(long.clone()));
        again.remove("env@http://b").unwrap();
        assert_eq!(token(open().load("env@http://b")), None);

        futures::executor::block_on(async {
            let service = Service::new().await.unwrap();
            service.default_collection().await.unwrap().lock(None).await.unwrap();
        });
        // Nothing on this bus can show a prompt, which counts as a dismissed one.
        let locked = opened_as(|keeping| *keeping == Keeping::Locked);
        assert!(locked.load("env@http://a").is_err());
        locked.save("env@http://c", &credential("while locked")).unwrap();
        assert_eq!(token(credentials.load("env@http://a")), Some(long.clone()));
        assert!(python(UNLOCK).0.wait().unwrap().success());
        locked.unlock();
        until(&locked, |keeping| *keeping == Keeping::Saved);
        assert_eq!(token(locked.load("env@http://a")), Some(long));
        assert_eq!(token(open().load("env@http://c")).as_deref(), Some("while locked"));

        drop(daemon);
        opened_as(|keeping| matches!(keeping, Keeping::SessionOnly(_)));

        let silent = "import dbus,time;bus=dbus.SessionBus();bus.request_name('org.freedesktop.secrets');time.sleep(99)";
        let _silent = python(silent);
        thread::sleep(Duration::from_secs(1));
        let started = Instant::now();
        let hung = open();
        assert!(started.elapsed() < Duration::from_millis(50));
        assert!(hung.load("env@http://a").is_err());
        let waited = started.elapsed();
        assert!(waited < Duration::from_secs(4), "{waited:?}");
        assert_eq!(*hung.keeping().borrow(), Keeping::NotAnswering);
        eprintln!("gave up on the hanging keyring after {waited:?}");
    }
}

#[cfg(windows)]
#[test]
fn windows_keeps_long_sign_ins_encrypted_and_apart() {
    let folder = Folder::new();
    let open = || Credentials::open("rs3-native-test", &folder.0);
    let long = "long-secret-".repeat(2000);
    let credentials = open();
    credentials.save("a", &credential("replaced")).unwrap();
    credentials.save("a", &credential(&long)).unwrap();
    credentials.save("b", &credential("other")).unwrap();
    assert_eq!(until(&credentials, |keeping| *keeping != Keeping::Checking), Keeping::Saved);
    assert_eq!(token(open().load("a")), Some(long));

    let file = |id| folder.0.join("credentials").join(files::name_for(id));
    let (stored, other) = (fs::read(file("a")).unwrap(), fs::read(file("b")).unwrap());
    assert!(!stored.windows(11).any(|part| part == b"long-secret"));
    fs::write(file("b"), &stored).unwrap();
    assert_eq!(token(open().load("b")), None, "another credential's file");
    fs::write(file("b"), &other[..other.len() / 2]).unwrap();
    assert_eq!(token(open().load("b")), None, "a cut file");
    open().save("b", &credential("again")).unwrap();
    assert_eq!(token(open().load("b")).as_deref(), Some("again"));
    open().remove("a").unwrap();
    assert!(!file("a").exists());
}

#[test]
fn a_second_start_hands_over_until_the_first_has_ended() {
    let folder = Folder::new();
    let (calls, called) = std::sync::mpsc::channel();
    let start = |message: &str| {
        let calls = calls.clone();
        claim(&folder.0, message, move |message| calls.send(message).unwrap()).unwrap()
    };
    let first = start("");
    assert!(matches!(first, Claim::First(_)));
    assert!(matches!(start("token"), Claim::HandedOver));
    assert_eq!(called.recv_timeout(Duration::from_secs(1)).unwrap(), "token");
    // What a crash leaves behind names a port nobody, or somebody else, listens on.
    drop(first);
    fs::write(folder.0.join("instance"), "1\nstale\n").unwrap();
    assert!(matches!(start(""), Claim::First(_)));
}

#[test]
fn moving_an_ssh_tunnel_preserves_the_direct_route_and_its_credential() {
    let (folder, vault) = (Folder::new(), FakeVault::default());
    let store = Store::at(&folder.0, &folder.0, vault.open());
    let direct = paired("a", "http://10.0.0.1:49100");
    let ssh = paired("a", "http://127.0.0.1:49101");
    store.connections.add(&direct).unwrap();
    store.connections.add_route(&ssh, Some(Via::Ssh(SshTarget::default()))).unwrap();
    let moved = store.move_route("a", "http://127.0.0.1:49102").unwrap();
    assert_eq!(moved, [Route::new("http://127.0.0.1:49102", ssh.route.credential()).unwrap(), direct.route]);
    assert_eq!(store.connections.list().unwrap().environments[0].routes().unwrap(), moved);
}
