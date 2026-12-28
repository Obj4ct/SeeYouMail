use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seeyoumail_platform::{ipc_pipe_name, spawn_ui_process, StoragePaths};
use seeyoumail_proto::{decode_payload, encode_frame, events, RpcPacket};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

pub struct IpcClient {
    next_id: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    tx: Mutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
}

impl IpcClient {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            next_id: AtomicU64::new(1),
            pending: Arc::new(Mutex::new(HashMap::new())),
            tx: Mutex::new(None),
        })
    }

    /// Connect to the running `seeyoumail-daemon.exe` Named Pipe (spawning daemon silently if missing).
    pub async fn connect_or_spawn(
        self: &Arc<Self>,
        paths: &StoragePaths,
        app: AppHandle,
        on_window_command: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), String> {
        let pipe_name = ipc_pipe_name();

        for attempt in 0..20 {
            match self.try_connect(&pipe_name, app.clone(), Arc::clone(&on_window_command)).await {
                Ok(()) => return Ok(()),
                Err(_) if attempt == 0 => {
                    let daemon_exe = paths.sibling_exe("seeyoumail-daemon.exe");
                    if daemon_exe.exists() {
                        let _ = spawn_ui_process(&daemon_exe, &["--silent"]);
                    }
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
            }
        }
        Err("无法连接到后台守护进程 seeyoumail-daemon.exe".to_string())
    }

    async fn try_connect(
        self: &Arc<Self>,
        pipe_name: &str,
        app: AppHandle,
        on_window_command: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), String> {
        #[cfg(windows)]
        {
            use tokio::net::windows::named_pipe::ClientOptions;
            let client = ClientOptions::new()
                .open(pipe_name)
                .map_err(|e| format!("open pipe failed: {e}"))?;

            let (mut reader, mut writer) = tokio::io::split(client);
            let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
            *self.tx.lock().unwrap() = Some(tx);

            let pending_reader = Arc::clone(&self.pending);
            let this_drop = Arc::clone(self);

            // Writer task
            tokio::spawn(async move {
                while let Some(frame) = rx.recv().await {
                    if writer.write_all(&frame).await.is_err() {
                        break;
                    }
                    let _ = writer.flush().await;
                }
            });

            // Reader task (responses + real-time push events)
            tokio::spawn(async move {
                let mut len_buf = [0u8; 4];
                loop {
                    if reader.read_exact(&mut len_buf).await.is_err() {
                        break;
                    }
                    let frame_len = u32::from_le_bytes(len_buf) as usize;
                    if frame_len == 0 || frame_len > seeyoumail_proto::MAX_FRAME_LEN {
                        break;
                    }
                    let mut payload = vec![0u8; frame_len];
                    if reader.read_exact(&mut payload).await.is_err() {
                        break;
                    }
                    let Ok(packet): Result<RpcPacket, _> = decode_payload(&payload) else {
                        continue;
                    };
                    if packet.is_response() {
                        if let Some(id) = packet.id {
                            if let Some(sender) = pending_reader.lock().unwrap().remove(&id) {
                                if let Some(err) = packet.error {
                                    let _ = sender.send(Err(err.message));
                                } else {
                                    let _ = sender.send(Ok(packet.result.unwrap_or(Value::Null)));
                                }
                            }
                        }
                    } else if packet.is_event() {
                        if let Some(method) = packet.method {
                            // Zero-latency native window restore for tray / toast clicks (<5ms hot open)
                            if method == events::WINDOW_COMMAND {
                                on_window_command();
                                if let Some(win) = app.get_webview_window("main") {
                                    let _ = win.show();
                                    let _ = win.unminimize();
                                    let _ = win.set_focus();
                                }
                            }
                            let _ = app.emit("daemon-event", serde_json::json!({
                                "event": method,
                                "payload": packet.params.unwrap_or(Value::Null),
                            }));
                        }
                    }
                }
                *this_drop.tx.lock().unwrap() = None;
            });
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (pipe_name, app);
            Err("unsupported OS".to_string())
        }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let packet = RpcPacket::request(id, method, params);
        let frame = encode_frame(&packet).map_err(|e| e.to_string())?;
        let (resp_tx, resp_rx) = oneshot::channel();

        self.pending.lock().unwrap().insert(id, resp_tx);

        let sent = {
            let guard = self.tx.lock().unwrap();
            match guard.as_ref() {
                Some(tx) => tx.send(frame).is_ok(),
                None => false,
            }
        };
        if !sent {
            self.pending.lock().unwrap().remove(&id);
            return Err("后台服务未连接".to_string());
        }

        tokio::time::timeout(Duration::from_secs(30), resp_rx)
            .await
            .map_err(|_| {
                self.pending.lock().unwrap().remove(&id);
                format!("RPC {method} 超时")
            })?
            .map_err(|_| "RPC 通道关闭".to_string())?
    }
}
