//! One thread for each topic that the phone watches, and none for the others.

use crate::config::{Config, Current};
use crate::message::{self, Action, Request, Topic, read_request, write_update};
use crate::{actions, ai, discord, games, media, stats, volume};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Reads one topic, and does what belongs to it. It lives on a single thread, where COM is ready
/// (multithreaded apartment), and only while the phone watches it.
pub(crate) trait Source {
    /// How it is now, or null if there is nothing to tell. It is sent only if it has changed.
    fn read(&mut self) -> Value;

    /// The error is shown on the phone. It must not reveal more than the phone needs to know.
    fn act(&mut self, _action: Action) -> Result<(), String> {
        Err("this cannot be done here".into())
    }

    /// JPEG or PNG, and no longer than [`MAX_PICTURE`].
    fn picture(&mut self, _name: &str) -> Option<Vec<u8>> {
        None
    }
}

/// So that it fits into a message as text.
pub(crate) const MAX_PICTURE: usize = 700 << 10;
/// The connection may carry a stream as well, on the same Wi-Fi. A picture must not get in its way.
const PIECE: usize = 16 << 10;
const PAUSE: Duration = Duration::from_millis(15);

/// Orders that may wait for one topic.
const WAITING: usize = 16;
/// Slows a phone down that asks without end. No finger is that fast.
const PACE: Duration = Duration::from_millis(5);
/// Older ones are dropped. After the PC was asleep, a second tap must not send it to sleep again.
const MAX_AGE: Duration = Duration::from_secs(3);

enum Order {
    Act(Action, Instant),
    Picture(String),
}

type Output<W> = Arc<Mutex<W>>;

fn interval(topic: Topic) -> Duration {
    Duration::from_millis(match topic {
        Topic::Stats => 1000,
        Topic::Media | Topic::Volume => 500,
        Topic::Discord => 250,
        Topic::Keys => 1000,
        Topic::Ai => 3000,
        Topic::Games => 30_000,
    })
}

fn open(topic: Topic, config: Arc<Current>) -> Box<dyn Source> {
    match topic {
        Topic::Stats => Box::new(stats::Stats::new()),
        Topic::Media => Box::new(media::Media::new()),
        Topic::Volume => Box::new(volume::Volume::new()),
        Topic::Keys => Box::new(actions::Keys::new(config)),
        Topic::Games => Box::new(games::Games::new()),
        Topic::Ai => Box::new(ai::Ai::new()),
        Topic::Discord => Box::new(discord::Discord::new(config)),
    }
}

/// Whether the user wants the phone to see this at all.
fn is_allowed(topic: Topic, config: &Config) -> bool {
    match topic {
        Topic::Stats | Topic::Keys | Topic::Games => true,
        Topic::Media | Topic::Volume => config.sound,
        Topic::Ai => config.ai,
        Topic::Discord => config.discord,
    }
}

/// Serves one phone until `input` ends.
pub fn run(
    folder: PathBuf,
    view_only: bool,
    mut input: impl Read,
    output: impl Write + Send + 'static,
) -> io::Result<()> {
    let config = Arc::new(Current::new(folder));
    let output = Arc::new(Mutex::new(output));
    let mut threads: BTreeMap<Topic, (SyncSender<Order>, JoinHandle<()>)> = BTreeMap::new();
    // They end as soon as they are done with what they are at.
    let mut ending: BTreeMap<Topic, JoinHandle<()>> = BTreeMap::new();
    while let Some(request) = read_request(&mut input)? {
        std::thread::sleep(PACE);
        let problem = match request {
            Err(_) => Some("Update Tether on the PC to do this"),
            Ok(Request::Watch(topics)) => {
                // Discord undoes what we muted when we leave it. Turning a page on the phone must
                // not open the microphone.
                let is_over = |topic: &Topic| !topics.contains(topic) && *topic != Topic::Discord;
                // Dropping the sender ends the thread.
                let over = threads.extract_if(.., |topic, _| is_over(topic));
                ending.extend(over.map(|(topic, (_, thread))| (topic, thread)));
                for topic in topics {
                    if threads.contains_key(&topic) {
                        continue;
                    }
                    // Never two of one kind, however fast the pages turn.
                    if let Some(old) = ending.remove(&topic) {
                        let _ = old.join();
                    }
                    let (orders, waiting) = sync_channel(WAITING);
                    let (config, output) = (config.clone(), output.clone());
                    let work = move || follow(topic, &config, &waiting, &output);
                    threads.insert(topic, (orders, std::thread::spawn(work)));
                }
                None
            }
            Ok(Request::Do(_)) if view_only => Some("The PC allows viewing only"),
            Ok(Request::Do(action)) => match threads.get(&action.topic()) {
                Some((orders, _)) => match orders.try_send(Order::Act(action, Instant::now())) {
                    Err(TrySendError::Full(_)) => Some("The PC is still busy with the last ones"),
                    _ => None,
                },
                None => Some("This is not on the panel now"),
            },
            Ok(Request::Picture(name)) => {
                let thread = Topic::of_picture(&name).and_then(|topic| threads.get(&topic));
                // A page of games asks for many at once. This waits, and so does the phone.
                if let Some((orders, _)) = thread {
                    let _ = orders.send(Order::Picture(name));
                }
                None
            }
        };
        if let Some(words) = problem {
            send(&output, &message::failed(words))?;
        }
    }
    Ok(())
}

fn send(output: &Output<impl Write>, update: &Value) -> io::Result<()> {
    let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
    write_update(&mut Slowly(&mut *output), update)
}

/// Writes long messages piece by piece.
struct Slowly<'a, W>(&'a mut W);

impl<W: Write> Write for Slowly<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let piece = &bytes[..bytes.len().min(PIECE)];
        self.0.write_all(piece)?;
        if piece.len() < bytes.len() {
            self.0.flush()?;
            std::thread::sleep(PAUSE);
        }
        Ok(piece.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn follow(
    topic: Topic,
    config: &Arc<Current>,
    orders: &Receiver<Order>,
    output: &Output<impl Write>,
) {
    let _com = Com::start();
    let mut source: Option<Box<dyn Source>> = None;
    let mut told: Option<Value> = None;
    loop {
        let now = if is_allowed(topic, &config.get()) {
            source
                .get_or_insert_with(|| open(topic, config.clone()))
                .read()
        } else {
            source = None;
            message::off()
        };
        if told.as_ref() != Some(&now) {
            if send(output, &message::state(topic, now.clone())).is_err() {
                return;
            }
            told = Some(now);
        }
        let answer = match orders.recv_timeout(interval(topic)) {
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
            // It may have been forbidden since the last look.
            Ok(_) if !is_allowed(topic, &config.get()) => continue,
            Ok(Order::Act(_, asked)) if asked.elapsed() > MAX_AGE => continue,
            Ok(Order::Act(action, _)) => {
                let result = source.as_mut().map(|source| source.act(action));
                match result {
                    Some(Err(words)) => message::failed(&words),
                    _ => continue,
                }
            }
            Ok(Order::Picture(name)) => {
                let bytes = source.as_mut().and_then(|source| source.picture(&name));
                let bytes = bytes.filter(|bytes| bytes.len() <= MAX_PICTURE);
                message::picture(&name, bytes.as_deref())
            }
        };
        if send(output, &answer).is_err() {
            return;
        }
    }
}

/// COM for this thread, for as long as this lives.
struct Com(bool);

impl Com {
    fn start() -> Self {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        // SAFETY: this is a new thread of our own, and `drop` undoes it.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: it was started on this thread. `follow` drops all sources before.
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<Vec<u8>>>);

    impl Write for Kept {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn answers(view_only: bool, requests: &[&str]) -> String {
        let mut input = Vec::new();
        for request in requests {
            input.extend((request.len() as u32).to_be_bytes());
            input.extend(request.as_bytes());
        }
        let kept = Kept::default();
        let folder = std::env::temp_dir().join("tether-panel-none");
        run(folder, view_only, &input[..], kept.clone()).unwrap();
        String::from_utf8_lossy(&kept.0.lock().unwrap()).into_owned()
    }

    #[test]
    fn what_is_not_shown_or_not_known_is_refused() {
        assert!(answers(false, &[r#"{"do":{"power":"lock"}}"#]).contains("not on the panel"));
        assert!(answers(false, &[r#"{"later":1}"#]).contains("Update Tether"));
        assert!(answers(true, &[r#"{"do":{"power":"lock"}}"#]).contains("viewing only"));
    }
}
