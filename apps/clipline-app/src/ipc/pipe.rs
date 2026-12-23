//! Private JSON-lines pipe. Only Electron owns stdin; no listening socket.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    any::{Any, TypeId},
    collections::{HashMap, HashSet},
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, mpsc, Arc, LazyLock, Mutex},
    time::Duration,
};

pub(crate) mod async_runtime {
    use std::{future::Future, sync::LazyLock};
    use tokio::{runtime::Runtime, task::JoinHandle};

    pub(super) static RUNTIME: LazyLock<Runtime> = LazyLock::new(crate::ipc::command_runtime);

    // Capture and game detector callbacks also arrive on non-Tokio threads.
    pub(crate) fn spawn<T: Send + 'static>(f: impl Future<Output = T> + Send + 'static) -> JoinHandle<T> {
        RUNTIME.spawn(f)
    }

    pub(crate) fn spawn_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
        RUNTIME.spawn_blocking(f)
    }
}

#[derive(Default)]
struct Application {
    states: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    assets: Mutex<HashSet<PathBuf>>,
}

#[derive(Clone, Default)]
pub(crate) struct AppHandle(Arc<Application>);

pub(crate) struct State<'a, T> {
    value: &'a T,
}

impl<'a, T> State<'a, T> {
    pub(crate) fn inner(&self) -> &'a T { self.value }
}

impl<T> std::ops::Deref for State<'_, T> {
    type Target = T;
    fn deref(&self) -> &T { self.value }
}

impl AppHandle {
    pub(crate) fn manage<T: Any + Send + Sync>(&mut self, state: T) {
        let app = Arc::get_mut(&mut self.0).expect("register states before starting workers");
        assert!(app.states.insert(TypeId::of::<T>(), Box::new(state)).is_none());
    }

    pub(crate) fn try_state<T: Any + Send + Sync>(&self) -> Option<State<'_, T>> {
        self.0.states.get(&TypeId::of::<T>())?.downcast_ref().map(|value| State { value })
    }

    pub(crate) fn state<T: Any + Send + Sync>(&self) -> State<'_, T> {
        self.try_state().unwrap_or_else(|| panic!("missing state {}", std::any::type_name::<T>()))
    }

    pub(crate) fn asset_protocol_scope(&self) -> &Self { self }

    pub(crate) fn run_on_main_thread(&self, task: impl FnOnce()) -> Result<(), String> {
        // Electron performs window operations on its main thread via the pipe.
        task();
        Ok(())
    }

    pub(crate) fn allow_file(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let mut assets = self.0.assets.lock().map_err(|e| e.to_string())?;
        if !assets.contains(path) { assets.insert(path.to_owned()); }
        Ok(())
    }

    // The scanner grants individual canonical files, never an entire directory.
    fn media_path(&self, path: &str) -> Result<Value, String> {
        let canonical = Path::new(path).canonicalize().map_err(|e| e.to_string())?;
        if !self.0.assets.lock().map_err(|e| e.to_string())?.contains(&canonical) {
            return Err("Media path not authorized".into());
        }
        serde_json::to_value(canonical).map_err(|e| e.to_string())
    }

    pub(crate) fn emit(&self, event: &str, payload: impl Serialize) -> Result<(), String> {
        emit(event, payload)
    }

    pub(crate) fn shell(&self, event: &str, payload: impl Serialize) -> Result<(), String> {
        shell(event, payload)
    }

    pub(crate) fn request<T: DeserializeOwned>(&self, event: &str, payload: impl Serialize) -> Result<T, String> {
        request(event, payload)
    }
}

pub(crate) fn request<T: DeserializeOwned>(event: &str, payload: impl Serialize) -> Result<T, String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    REPLIES.lock().unwrap().as_mut().ok_or("Electron disconnected")?.insert(id, tx);
    let result = send(json!({"request": id, "shell": event, "payload": payload})).and_then(|_| {
        rx.recv_timeout(Duration::from_secs(120)).map_err(|e| format!("{event}: {e}"))?
    });
    if let Some(replies) = REPLIES.lock().unwrap().as_mut() {
        replies.remove(&id);
    }
    serde_json::from_value(result?).map_err(|e| e.to_string())
}

pub(crate) fn shell(event: &str, payload: impl Serialize) -> Result<(), String> {
    send(json!({"shell":event, "payload":payload}))
}

pub(crate) fn emit(event: &str, payload: impl Serialize) -> Result<(), String> {
    send(json!({"event":event, "payload":payload}))
}

fn send(message: Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(&message).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    io::stdout().lock().write_all(&bytes).map_err(|e| e.to_string())
}

type Reply = Result<Value, String>;
pub(crate) type Task = tokio::task::JoinHandle<Reply>;
type Replies = HashMap<u64, mpsc::Sender<Reply>>;
static REPLIES: LazyLock<Mutex<Option<Replies>>> = LazyLock::new(|| Mutex::new(Some(HashMap::new())));

#[derive(Deserialize)]
#[serde(untagged)]
enum Input {
    Reply { reply: u64, value: Option<Value>, error: Option<String> },
    Command { id: u64, command: String, args: Value },
    #[serde(skip)]
    Exit,
}

static COMMANDS: LazyLock<(mpsc::Sender<Input>, Mutex<mpsc::Receiver<Input>>)> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel();
    (tx, Mutex::new(rx))
});

// Only the owner of the bounded recorder shutdown can release the main
// thread. In particular, EOF may arrive while an update is finalizing a clip.
pub(crate) fn exit() {
    let _ = COMMANDS.0.send(Input::Exit);
}

pub(crate) fn run() {
    // Responses to native requests must flow even while setup registers hotkeys.
    std::thread::spawn(|| {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            match serde_json::from_str(&line) {
                Ok(Input::Reply { reply, value, error }) => {
                    if let Some(tx) = REPLIES.lock().unwrap().as_mut().and_then(|map| map.remove(&reply)) {
                        let _ = tx.send(error.map_or_else(|| Ok(value.unwrap_or_default()), Err));
                    }
                }
                Ok(cmd) => { if COMMANDS.0.send(cmd).is_err() { break; } }
                Err(error) => eprintln!("Invalid Electron message: {error}"),
            }
        }
        REPLIES.lock().unwrap().take();
        let _ = COMMANDS.0.send(Input::Command { id: 0, command: "quit".into(), args: Value::Null });
    });
    let _guard = async_runtime::RUNTIME.enter();
    crate::app::run();
}

pub(crate) fn serve(app: &AppHandle) {
    let commands = COMMANDS.1.lock().unwrap();
    while let Ok(Input::Command { id, command, args }) = commands.recv() {
        let handle = app.clone();
        let task = match command.as_str() {
            "quit" => {
                crate::app::quit_app(app);
                continue;
            }
            "media_path" => async_runtime::spawn_blocking(move || handle.media_path(args["path"].as_str().unwrap_or_default())),
            "image_response" => async_runtime::spawn(async move {
                Ok(crate::image_proxy::image_response(&handle, args["url"].as_str().unwrap_or_default()).await)
            }),
            _ => match crate::app::dispatch::dispatch(handle, &command, args) {
                Some(task) => task,
                None => {
                    let _ = send(json!({"id":id, "error":"Unknown command"}));
                    continue;
                }
            },
        };
        let respond = async move {
            let response = match task.await.unwrap_or_else(|e| Err(e.to_string())) {
                Ok(value) => json!({"id":id, "value":value}),
                Err(error) => json!({"id":id, "error":error}),
            };
            let _ = send(response);
        };
        // Preserve capture/release order across window teardown. Shell replies
        // are handled by the independent reader even during registration.
        if matches!(command.as_str(), "window_changed" | "set_hotkey_capture_active") {
            async_runtime::RUNTIME.block_on(respond);
        } else {
            async_runtime::spawn(respond);
        }
    }
}
