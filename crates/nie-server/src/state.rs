use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;

use nie_app::Workspace;
use nie_ollama::Timeouts;
use tokio::sync::Notify;

/// How the server looks for Ollama.
#[derive(Debug, Clone)]
pub struct OllamaProbe {
    /// Timeouts for each address tried.
    pub timeouts: Timeouts,
    /// The value of `OLLAMA_HOST`, if set.
    pub env_host: Option<String>,
    /// Extra addresses to try after the standard candidates.
    pub fallback_addresses: Vec<String>,
}

impl Default for OllamaProbe {
    fn default() -> Self {
        Self {
            timeouts: Timeouts::default(),
            env_host: std::env::var("OLLAMA_HOST").ok().filter(|v| !v.trim().is_empty()),
            fallback_addresses: Vec::new(),
        }
    }
}

/// What every request handler shares.
#[derive(Clone)]
pub struct AppState {
    workspace: Arc<Workspace>,
    port: Arc<AtomicU16>,
    ollama: Arc<OllamaProbe>,
    port_changed: Arc<Notify>,
}

impl AppState {
    /// State for a server that is listening on `runtime_port`.
    pub fn new(workspace: Arc<Workspace>, runtime_port: u16) -> Self {
        Self {
            workspace,
            port: Arc::new(AtomicU16::new(runtime_port)),
            ollama: Arc::new(OllamaProbe::default()),
            port_changed: Arc::new(Notify::new()),
        }
    }

    /// Use a different way of looking for Ollama (tests use short timeouts).
    pub fn with_ollama(mut self, probe: OllamaProbe) -> Self {
        self.ollama = Arc::new(probe);
        self
    }

    /// The workspace the API works on.
    pub fn workspace(&self) -> &Arc<Workspace> {
        &self.workspace
    }

    /// The port the server is listening on right now. The Host and Origin checks use it.
    pub fn runtime_port(&self) -> u16 {
        self.port.load(Ordering::SeqCst)
    }

    /// Record that the listener moved to another port.
    pub fn set_runtime_port(&self, port: u16) {
        self.port.store(port, Ordering::SeqCst);
    }

    /// Signalled when the user chose a different port and the listener must be rebuilt.
    pub fn port_changed(&self) -> Arc<Notify> {
        Arc::clone(&self.port_changed)
    }

    pub(crate) fn ollama(&self) -> &OllamaProbe {
        &self.ollama
    }
}
