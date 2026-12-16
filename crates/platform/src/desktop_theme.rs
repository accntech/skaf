//! Window-independent desktop appearance tracking.

#[cfg(any(target_os = "linux", test))]
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopAppearance {
    Light,
    Dark,
}

#[cfg(any(target_os = "linux", test))]
struct State {
    // Outer None means no answer has arrived. A reported None still wakes the UI once.
    last_answer: Option<Option<DesktopAppearance>>,
    active: bool,
}

#[cfg(any(target_os = "linux", test))]
struct Shared {
    state: Mutex<State>,
    wake: Box<dyn Fn() + Send + Sync>,
}

#[cfg(any(target_os = "linux", test))]
impl Shared {
    fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self { state: Mutex::new(State { last_answer: None, active: true }), wake: Box::new(wake) }
    }

    fn get(&self) -> Option<DesktopAppearance> {
        self.state.lock().ok()?.last_answer.flatten()
    }

    fn publish(&self, next: Option<DesktopAppearance>) {
        let notify = self.state.lock().is_ok_and(|mut state| {
            let previous = state.last_answer.replace(next);
            state.active && previous != Some(next)
        });
        // The wake callback can read this cache itself.
        if notify {
            (self.wake)();
        }
    }
}

#[cfg(any(target_os = "linux", test))]
struct Subscription {
    cancel: async_channel::Sender<()>,
    worker: std::thread::JoinHandle<()>,
}

pub struct DesktopTheme {
    #[cfg(any(target_os = "linux", test))]
    shared: Arc<Shared>,
    #[cfg(any(target_os = "linux", test))]
    subscription: Option<Subscription>,
}

impl DesktopTheme {
    /// Follow the settings portal on Linux. Other window integrations provide
    /// their own appearance events.
    pub fn start(wake: impl Fn() + Send + Sync + 'static) -> Self {
        #[cfg(target_os = "linux")]
        {
            Self::spawn(wake, portal::watch)
        }
        #[cfg(all(not(target_os = "linux"), test))]
        {
            Self { shared: Arc::new(Shared::new(wake)), subscription: None }
        }
        #[cfg(not(any(target_os = "linux", test)))]
        {
            drop(wake);
            Self {}
        }
    }

    pub fn get(&self) -> Option<DesktopAppearance> {
        #[cfg(any(target_os = "linux", test))]
        {
            self.shared.get()
        }
        #[cfg(not(any(target_os = "linux", test)))]
        {
            None
        }
    }

    /// Preserve cached settings even while the user overrides the desktop appearance.
    pub fn set_active(&self, active: bool) {
        #[cfg(any(target_os = "linux", test))]
        if let Ok(mut state) = self.shared.state.lock() {
            state.active = active;
        }
        #[cfg(not(any(target_os = "linux", test)))]
        let _ = active;
    }

    #[cfg(any(target_os = "linux", test))]
    fn spawn<F, T>(wake: impl Fn() + Send + Sync + 'static, task: T) -> Self
    where
        F: std::future::Future<Output = ()>,
        T: FnOnce(Arc<Shared>) -> F + Send + 'static,
    {
        let shared = Arc::new(Shared::new(wake));
        let source = Arc::clone(&shared);
        let (cancel, cancellation) = async_channel::bounded::<()>(1);
        let subscription = std::thread::Builder::new()
            .name("baya-pdf-desktop-theme".to_owned())
            .spawn(move || {
                futures_lite::future::block_on(futures_lite::future::race(
                    async {
                        let _ = cancellation.recv().await;
                    },
                    async {
                        task(source).await;
                    },
                ));
            })
            .ok()
            .map(|worker| Subscription { cancel, worker });
        Self { shared, subscription }
    }
}

#[cfg(any(target_os = "linux", test))]
impl Drop for DesktopTheme {
    fn drop(&mut self) {
        self.set_active(false);
        if let Some(subscription) = self.subscription.take() {
            subscription.cancel.close();
            // A callback can release the final handle on the worker itself.
            if subscription.worker.thread().id() != std::thread::current().id() {
                let _ = subscription.worker.join();
            }
        }
    }
}

#[cfg(any(target_os = "linux", test))]
mod portal {
    use super::{DesktopAppearance, Shared};
    use futures_lite::StreamExt;
    use std::{sync::Arc, time::Duration};
    use zbus::{
        Connection, Message,
        zvariant::{OwnedValue, Value},
    };

    const DESTINATION: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const INTERFACE: &str = "org.freedesktop.portal.Settings";
    const KEY: &str = "color-scheme";
    const NAMESPACE: &str = "org.freedesktop.appearance";
    const GNOME_NAMESPACE: &str = "org.gnome.desktop.interface";

    #[derive(Clone, Copy)]
    enum Source {
        Desktop,
        Gnome,
    }

    impl Source {
        fn name(self) -> &'static str {
            match self {
                Self::Desktop => NAMESPACE,
                Self::Gnome => GNOME_NAMESPACE,
            }
        }

        fn preference(self, wire: &Value<'_>) -> Option<Option<DesktopAppearance>> {
            use DesktopAppearance::{Dark, Light};
            match (self, wire) {
                (Self::Desktop, Value::U32(code)) => Some(match code {
                    1 => Some(Dark),
                    2 => Some(Light),
                    _ => None,
                }),
                (Self::Gnome, Value::Str(code)) => Some(match code.as_str() {
                    "prefer-dark" => Some(Dark),
                    "prefer-light" => Some(Light),
                    _ => None,
                }),
                _ => None,
            }
        }

        fn read(self, message: &Message) -> Option<DesktopAppearance> {
            // Portal v1 Read uses a variant inside the reply's variant.
            let value: OwnedValue = message.body().deserialize().ok()?;
            match &*value {
                Value::Value(inner) => self.preference(inner).flatten(),
                _ => None,
            }
        }

        #[cfg(test)]
        fn signal_preference(self, message: &Message) -> Option<Option<DesktopAppearance>> {
            let (source, preference) = change(message)?;
            (source.name() == self.name()).then_some(preference)
        }
    }

    fn change(message: &Message) -> Option<(Source, Option<DesktopAppearance>)> {
        let body = message.body();
        let (namespace, key, value) = body.deserialize::<(&str, &str, OwnedValue)>().ok()?;
        let source = match namespace {
            NAMESPACE => Source::Desktop,
            GNOME_NAMESPACE => Source::Gnome,
            _ => return None,
        };
        if key != KEY {
            return None;
        }
        Some((source, source.preference(&value)?))
    }

    #[derive(Default)]
    struct Preferences {
        desktop: Option<DesktopAppearance>,
        gnome: Option<DesktopAppearance>,
    }

    impl Preferences {
        fn receive(&mut self, source: Source, choice: Option<DesktopAppearance>) {
            match source {
                Source::Desktop => self.desktop = choice,
                Source::Gnome => self.gnome = choice,
            }
        }

        fn current(&self) -> Option<DesktopAppearance> {
            combined(self.desktop, self.gnome)
        }
    }

    fn combined(desktop: Option<DesktopAppearance>, gnome: Option<DesktopAppearance>) -> Option<DesktopAppearance> {
        desktop.or(gnome)
    }

    pub(super) async fn watch(shared: Arc<Shared>) {
        let result = async {
            let connection = zbus::connection::Builder::session()?.method_timeout(Duration::from_secs(5)).build().await?;
            watch_connection(&shared, connection).await
        }
        .await;
        // Any termination clears the cache, including a vanishing session bus.
        let _: zbus::Result<()> = result;
        shared.publish(None);
    }

    async fn watch_connection(shared: &Shared, connection: Connection) -> zbus::Result<()> {
        // A single queue preserves arrival order. Match the key at position 1
        // and accept both namespaces, checking the source during decoding.
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(DESTINATION)?
            .path(PATH)?
            .interface(INTERFACE)?
            .member("SettingChanged")?
            .arg(1, KEY)?
            .build();
        let mut events = zbus::MessageStream::for_match_rule(rule, &connection, Some(64)).await?;
        let mut settings = Preferences::default();
        // Subscribe before reading the snapshot. A portal can send a new value
        // while its Read handler is waiting to return an older one.
        for source in [Source::Desktop, Source::Gnome] {
            if let Ok(reply) = connection.call_method(Some(DESTINATION), PATH, Some(INTERFACE), "Read", &(source.name(), KEY)).await {
                settings.receive(source, source.read(&reply));
            }
        }
        shared.publish(settings.current());
        while let Some(event) = events.next().await {
            if let Some((source, choice)) = change(&event?) {
                settings.receive(source, choice);
                shared.publish(settings.current());
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn read_reply(reply: &Message) -> Option<DesktopAppearance> {
        Source::Desktop.read(reply)
    }

    #[cfg(test)]
    fn read_gnome_reply(reply: &Message) -> Option<DesktopAppearance> {
        Source::Gnome.read(reply)
    }

    #[cfg(test)]
    fn setting_changed(message: &Message) -> Option<Option<DesktopAppearance>> {
        Source::Desktop.signal_preference(message)
    }

    #[cfg(test)]
    fn gnome_setting_changed(message: &Message) -> Option<Option<DesktopAppearance>> {
        Source::Gnome.signal_preference(message)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn reply(value: Value<'_>) -> zbus::Message {
            let call = zbus::Message::method_call(PATH, "Read").unwrap().build(&(NAMESPACE, KEY)).unwrap();
            zbus::Message::method_return(&call.header()).unwrap().build(&value).unwrap()
        }

        fn signal(namespace: &str, key: &str, value: Value<'_>) -> zbus::Message {
            zbus::Message::signal(PATH, INTERFACE, "SettingChanged").unwrap().build(&(namespace, key, value)).unwrap()
        }

        #[test]
        fn legacy_read_decodes_documented_double_variant_numeric_values() {
            // Keep the native subscription implementation typechecked on non-Linux test hosts.
            let _native_backend = watch;
            for (number, expected) in [(0, None), (1, Some(DesktopAppearance::Dark)), (2, Some(DesktopAppearance::Light)), (u32::MAX, None)] {
                assert_eq!(read_reply(&reply(Value::Value(Box::new(Value::U32(number))))), expected);
            }
        }

        #[test]
        fn legacy_read_refuses_strings_wrong_types_and_extra_nesting() {
            assert_eq!(read_reply(&reply(Value::Value(Box::new(Value::from("prefer-dark"))))), None);
            assert_eq!(read_reply(&reply(Value::Value(Box::new(Value::I32(1))))), None);
            assert_eq!(read_reply(&reply(Value::Value(Box::new(Value::Value(Box::new(Value::U32(1))))))), None);
            assert_eq!(read_reply(&reply(Value::U32(1))), None);
        }

        #[test]
        fn signals_distinguish_no_preference_from_unrelated_or_malformed_updates() {
            assert_eq!(setting_changed(&signal(NAMESPACE, KEY, Value::U32(1))), Some(Some(DesktopAppearance::Dark)));
            assert_eq!(setting_changed(&signal(NAMESPACE, KEY, Value::U32(2))), Some(Some(DesktopAppearance::Light)));
            assert_eq!(setting_changed(&signal(NAMESPACE, KEY, Value::U32(0))), Some(None));
            assert_eq!(setting_changed(&signal(NAMESPACE, KEY, Value::U32(1234))), Some(None));
            assert_eq!(setting_changed(&signal("org.gnome.desktop.interface", KEY, Value::U32(1))), None);
            assert_eq!(setting_changed(&signal(NAMESPACE, "contrast", Value::U32(1))), None);
            assert_eq!(setting_changed(&signal(NAMESPACE, KEY, Value::from("prefer-dark"))), None);
            assert_eq!(setting_changed(&signal(NAMESPACE, KEY, Value::Value(Box::new(Value::U32(1))))), None);
            let wrong_body = zbus::Message::signal(PATH, INTERFACE, "SettingChanged").unwrap().build(&(NAMESPACE, KEY)).unwrap();
            assert_eq!(setting_changed(&wrong_body), None);
        }

        #[test]
        fn the_gnome_schema_answers_when_the_freedesktop_one_states_no_preference() {
            // XFCE's portal proxies only the GSettings schemas; its answer is a string.
            assert_eq!(read_gnome_reply(&reply(Value::Value(Box::new(Value::from("prefer-dark"))))), Some(DesktopAppearance::Dark));
            assert_eq!(read_gnome_reply(&reply(Value::Value(Box::new(Value::from("prefer-light"))))), Some(DesktopAppearance::Light));
            assert_eq!(read_gnome_reply(&reply(Value::Value(Box::new(Value::from("default"))))), None);
            assert_eq!(read_gnome_reply(&reply(Value::Value(Box::new(Value::U32(1))))), None);
            assert_eq!(read_gnome_reply(&reply(Value::from("prefer-dark"))), None);
            assert_eq!(gnome_setting_changed(&signal(GNOME_NAMESPACE, KEY, Value::from("prefer-dark"))), Some(Some(DesktopAppearance::Dark)));
            assert_eq!(gnome_setting_changed(&signal(GNOME_NAMESPACE, KEY, Value::from("default"))), Some(None));
            assert_eq!(gnome_setting_changed(&signal(GNOME_NAMESPACE, "gtk-theme", Value::from("prefer-dark"))), None);
            assert_eq!(gnome_setting_changed(&signal(NAMESPACE, KEY, Value::from("prefer-dark"))), None);
            assert_eq!(gnome_setting_changed(&signal(GNOME_NAMESPACE, KEY, Value::U32(1))), None);
            // The freedesktop answer wins when it states one (KDE answers only that one).
            assert_eq!(combined(Some(DesktopAppearance::Light), Some(DesktopAppearance::Dark)), Some(DesktopAppearance::Light));
            assert_eq!(combined(None, Some(DesktopAppearance::Dark)), Some(DesktopAppearance::Dark));
            assert_eq!(combined(None, None), None);
        }

        #[test]
        #[cfg(target_os = "linux")]
        #[ignore = "requires dbus-daemon; uses only a private test session bus"]
        fn private_bus_delayed_read_keeps_queued_changes_and_wakes_idle_tracker() {
            use crate::desktop_theme::DesktopTheme;
            use std::io::BufRead;
            use std::process::{Command, Stdio};
            use std::sync::{OnceLock, Weak, mpsc};
            use std::time::{Duration, Instant};

            struct Daemon(std::process::Child);
            impl Drop for Daemon {
                fn drop(&mut self) {
                    let _ = self.0.kill();
                    let _ = self.0.wait();
                }
            }
            struct Settings {
                captured: mpsc::Sender<()>,
                release: async_channel::Receiver<()>,
            }
            #[zbus::interface(name = "org.freedesktop.portal.Settings")]
            impl Settings {
                async fn read(&self, namespace: &str, key: &str) -> zbus::fdo::Result<OwnedValue> {
                    if namespace != NAMESPACE || key != KEY {
                        return Err(zbus::fdo::Error::InvalidArgs("unknown setting".into()));
                    }
                    // Capture Light before a later Dark signal, then deliberately return the
                    // stale snapshot after that signal. Reply ordering cannot date this value.
                    let snapshot = Value::Value(Box::new(Value::U32(2)));
                    self.captured.send(()).map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?;
                    self.release.recv().await.map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?;
                    OwnedValue::try_from(snapshot).map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
                }
            }
            fn wait_for(tracker: &DesktopTheme, appearance: Option<DesktopAppearance>) {
                let deadline = Instant::now() + Duration::from_secs(5);
                while tracker.get() != appearance {
                    assert!(Instant::now() < deadline, "tracker did not consume the setting signal");
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            fn emit(connection: &zbus::Connection, number: u32) {
                futures_lite::future::block_on(connection.emit_signal(
                    None::<&str>,
                    PATH,
                    INTERFACE,
                    "SettingChanged",
                    &(NAMESPACE, KEY, OwnedValue::from(number)),
                ))
                .unwrap();
            }

            let child = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                // Abstract sockets disappear with the daemon, even if a test fails.
                .arg(format!("--address=unix:abstract=baya-pdf-theme-test-{}", std::process::id()))
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let mut daemon = Daemon(child);
            let mut address = String::new();
            std::io::BufReader::new(daemon.0.stdout.take().unwrap()).read_line(&mut address).unwrap();
            assert!(!address.trim().is_empty());
            let (captured, capture_seen) = mpsc::channel();
            let (release, released) = async_channel::bounded(1);
            let server = futures_lite::future::block_on(
                zbus::connection::Builder::address(address.trim())
                    .unwrap()
                    .name(DESTINATION)
                    .unwrap()
                    .serve_at(PATH, Settings { captured, release: released })
                    .unwrap()
                    .build(),
            )
            .unwrap();
            let client = futures_lite::future::block_on(
                zbus::connection::Builder::address(address.trim()).unwrap().method_timeout(Duration::from_secs(5)).build(),
            )
            .unwrap();
            let source = Arc::new(OnceLock::<Weak<Shared>>::new());
            let observed = Arc::clone(&source);
            let (wake, woke) = mpsc::channel();
            let tracker = DesktopTheme::spawn(
                move || {
                    wake.send(observed.get().unwrap().upgrade().unwrap().get()).unwrap();
                },
                move |shared| async move {
                    watch_connection(&shared, client).await.unwrap();
                },
            );
            source.set(Arc::downgrade(&tracker.shared)).unwrap();
            capture_seen.recv_timeout(Duration::from_secs(5)).unwrap();
            emit(&server, 1);
            release.send_blocking(()).unwrap();
            assert_eq!(woke.recv_timeout(Duration::from_secs(5)).unwrap(), Some(DesktopAppearance::Light));
            assert_eq!(woke.recv_timeout(Duration::from_secs(5)).unwrap(), Some(DesktopAppearance::Dark));
            assert_eq!(tracker.get(), Some(DesktopAppearance::Dark));

            emit(&server, 2);
            assert_eq!(woke.recv_timeout(Duration::from_secs(5)).unwrap(), Some(DesktopAppearance::Light));
            emit(&server, 0);
            assert_eq!(woke.recv_timeout(Duration::from_secs(5)).unwrap(), None);
            tracker.set_active(false);
            emit(&server, 1);
            wait_for(&tracker, Some(DesktopAppearance::Dark));
            emit(&server, 2);
            wait_for(&tracker, Some(DesktopAppearance::Light));
            assert!(matches!(woke.try_recv(), Err(mpsc::TryRecvError::Empty)));
            tracker.set_active(true);
            assert_eq!(tracker.get(), Some(DesktopAppearance::Light));
            emit(&server, 1);
            assert_eq!(woke.recv_timeout(Duration::from_secs(5)).unwrap(), Some(DesktopAppearance::Dark));
            // Closing the tracker must cancel an idle bus subscription and join the worker.
            drop(tracker);
            drop(server);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn initial_and_changed_results_wake_after_publication_but_duplicates_do_not() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&wakes);
        let source = Arc::new(std::sync::OnceLock::<std::sync::Weak<Shared>>::new());
        let observed_source = Arc::clone(&source);
        let (snapshot, snapshots) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared::new(move || {
            snapshot.send(observed_source.get().unwrap().upgrade().unwrap().get()).unwrap();
            observed.fetch_add(1, Ordering::Relaxed);
        }));
        source.set(Arc::downgrade(&shared)).unwrap();
        shared.publish(None);
        assert_eq!(snapshots.try_recv().unwrap(), None);
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        shared.publish(None);
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        shared.publish(Some(DesktopAppearance::Dark));
        assert_eq!(snapshots.try_recv().unwrap(), Some(DesktopAppearance::Dark));
        assert_eq!(shared.get(), Some(DesktopAppearance::Dark));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
        shared.publish(Some(DesktopAppearance::Dark));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
        shared.publish(Some(DesktopAppearance::Light));
        assert_eq!(snapshots.try_recv().unwrap(), Some(DesktopAppearance::Light));
        assert_eq!(shared.get(), Some(DesktopAppearance::Light));
        assert_eq!(wakes.load(Ordering::Relaxed), 3);
        shared.publish(None);
        assert_eq!(snapshots.try_recv().unwrap(), None);
        assert_eq!(shared.get(), None);
        assert_eq!(wakes.load(Ordering::Relaxed), 4);
        assert!(matches!(snapshots.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
    }

    #[test]
    fn manual_mode_caches_changes_without_waking_and_system_resumes_latest_value() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&wakes);
        let tracker = DesktopTheme::spawn(
            move || {
                observed.fetch_add(1, Ordering::Relaxed);
            },
            |_| futures_lite::future::pending(),
        );
        tracker.set_active(false);
        tracker.shared.publish(Some(DesktopAppearance::Dark));
        tracker.shared.publish(Some(DesktopAppearance::Light));
        assert_eq!(tracker.get(), Some(DesktopAppearance::Light));
        assert_eq!(wakes.load(Ordering::Relaxed), 0);
        tracker.set_active(true);
        assert_eq!(tracker.get(), Some(DesktopAppearance::Light));
        tracker.shared.publish(Some(DesktopAppearance::Dark));
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn dropping_tracker_cancels_and_joins_an_idle_worker() {
        struct Finished(Arc<AtomicBool>);
        impl Drop for Finished {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let finished = Arc::new(AtomicBool::new(false));
        let worker_finished = Arc::clone(&finished);
        let (ready, waiting) = std::sync::mpsc::channel();
        let tracker = DesktopTheme::spawn(
            || {},
            move |_| async move {
                let _finished = Finished(worker_finished);
                ready.send(()).unwrap();
                futures_lite::future::pending::<()>().await;
            },
        );
        waiting.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        drop(tracker);
        assert!(finished.load(Ordering::Acquire));
    }

    #[test]
    #[cfg(not(target_os = "linux"))]
    fn native_non_linux_tracker_is_inert() {
        let tracker = DesktopTheme::start(|| panic!("non-Linux tracker must not wake"));
        assert_eq!(tracker.get(), None);
        tracker.set_active(false);
        tracker.set_active(true);
    }
}
