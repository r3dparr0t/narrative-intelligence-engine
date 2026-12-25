use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use nie_app::Workspace;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::api::router;
use crate::state::{AppState, OllamaProbe};

/// How many ports after the preferred one are tried when it is taken.
const FALLBACK_SPAN: u16 = 20;

/// How the server starts.
#[derive(Debug, Clone, Default)]
pub struct ServerOptions {
    /// The port to try first. `0` lets the system choose (used by tests).
    pub preferred_port: u16,
    /// How Ollama is looked for; `None` uses the defaults.
    pub ollama: Option<OllamaProbe>,
}

/// Bind `127.0.0.1` on `preferred`, or on the next free port after it. Returns the listener and
/// the port actually used. Only loopback is ever bound (ARCHITECTURE §9).
pub async fn bind_with_fallback(preferred: u16) -> io::Result<(TcpListener, u16)> {
    if preferred == 0 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        return Ok((listener, port));
    }
    let mut last_error = None;
    for offset in 0..=FALLBACK_SPAN {
        let Some(port) = preferred.checked_add(offset) else { break };
        match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => return Ok((listener, port)),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => last_error = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::new(io::ErrorKind::AddrInUse, "no free port was found")))
}

/// A server that is running in the background.
pub struct RunningServer {
    state: AppState,
    quit: Arc<Notify>,
    task: JoinHandle<()>,
}

/// Start the server. The listener moves to a new port by itself when the user changes the port
/// in the settings (PRODUCT_REQUIREMENTS UI-7b).
pub async fn start(workspace: Arc<Workspace>, options: ServerOptions) -> io::Result<RunningServer> {
    let (listener, port) = bind_with_fallback(options.preferred_port).await?;
    let mut state = AppState::new(workspace, port);
    if let Some(probe) = options.ollama {
        state = state.with_ollama(probe);
    }
    let quit = Arc::new(Notify::new());
    let task = tokio::spawn(run(listener, state.clone(), Arc::clone(&quit)));
    Ok(RunningServer { state, quit, task })
}

impl RunningServer {
    /// The port the server is listening on now.
    pub fn port(&self) -> u16 {
        self.state.runtime_port()
    }

    /// The state the API shares (for tests and for the program that starts the server).
    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// The address of the page.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port())
    }

    /// Stop listening and wait for the server to finish. A running job is not touched: it only
    /// ever saves in one transaction at its end, so ending the program cannot leave a partial
    /// scan (contract P4).
    pub async fn shutdown(self) {
        self.quit.notify_one();
        let _ = self.task.await;
    }

    /// Wait until the server stops by itself.
    pub async fn wait(self) {
        let _ = self.task.await;
    }
}

async fn run(mut listener: TcpListener, state: AppState, quit: Arc<Notify>) {
    let app = router(state.clone());
    loop {
        let wanted_quit = Arc::new(AtomicBool::new(false));
        let signal = {
            let state = state.clone();
            let quit = Arc::clone(&quit);
            let wanted_quit = Arc::clone(&wanted_quit);
            async move {
                let changed = state.port_changed();
                loop {
                    tokio::select! {
                        _ = quit.notified() => {
                            wanted_quit.store(true, Ordering::SeqCst);
                            return;
                        }
                        _ = changed.notified() => {
                            // Ignore a stale signal: only a port that differs asks for a restart.
                            if state.workspace().settings().port != state.runtime_port() {
                                return;
                            }
                        }
                    }
                }
            }
        };
        let served = axum::serve(listener, app.clone()).with_graceful_shutdown(signal).await;
        if served.is_err() || wanted_quit.load(Ordering::SeqCst) {
            return;
        }
        // The user chose another port: listen there. If it was taken in the meantime, the next
        // free one is used and the page is told through `runtime.port_differs`.
        let wanted = state.workspace().settings().port;
        match bind_with_fallback(wanted).await {
            Ok((new_listener, port)) => {
                state.set_runtime_port(port);
                listener = new_listener;
            }
            Err(_) => return,
        }
    }
}

/// The address a client can reach a listener on.
pub fn local_url(address: SocketAddr) -> String {
    format!("http://{address}/")
}
