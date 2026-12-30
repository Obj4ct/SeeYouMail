use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::params;
use seeyoumail_core::{
    carddav, db, export, imap, oauth, providers::ProviderRegistry, save_config, smtp, updater,
};
use seeyoumail_platform::{current_memory_stats, open_url_in_browser, set_autostart, trim_working_set};
use seeyoumail_proto::{
    error_codes, events, methods, AccountAddParams, AccountIdParams, AccountSummary,
    AccountTestParams, AccountTestResult, AccountUpdateParams, AccountUpdateProxyParams, AckResult,
    AppConfig, AuthType, ContactsSyncParams, ContactsSyncResult, DaemonStatusResult,
    DownloadAttachmentParams, DownloadAttachmentResult, DraftDeleteParams, DraftSaveParams,
    DraftSaveResult, ExportEmlParams, FetchBodyParams, FolderCreateParams, FolderCreateResult,
    FolderDeleteParams, FolderRenameParams, MessageDeleteParams, MessageIdsFlagParams,
    MessageMoveParams, MessageSetAsideParams, OAuthPollParams, OAuthPollResult, OAuthStartParams,
    OAuthStartResult, OutboxEnqueueParams, OutboxEnqueueResult, OutboxIdParams, OutboxStatusEvent,
    OutboxUndoResult, RpcPacket, SenderTrustParams, ShowWindowParams, SyncTriggerParams,
    UiClosingParams, UiHeartbeatParams, UiHelloParams, UiHelloResult,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::state::{DaemonState, OAuthSessionState};

pub async fn run_ipc_server(pipe_name: &str, state: Arc<DaemonState>) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ServerOptions;
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(pipe_name)?;

        loop {
            if state.shutdown_flag.load(Ordering::SeqCst) {
                break;
            }
            server.connect().await?;
            let connected = server;
            server = ServerOptions::new().create(pipe_name)?;
            let conn_state = Arc::clone(&state);
            tokio::spawn(async move {
                handle_client_connection(connected, conn_state).await;
            });
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (pipe_name, state);
    }
    Ok(())
}

#[cfg(windows)]
async fn handle_client_connection(
    mut pipe: tokio::net::windows::named_pipe::NamedPipeServer,
    state: Arc<DaemonState>,
) {
    state.ui_clients.fetch_add(1, Ordering::Relaxed);
    state.touch_activity();
    let mut rx = state.event_tx.subscribe();
    let mut len_buf = [0u8; 4];

    loop {
        tokio::select! {
            read_res = pipe.read_exact(&mut len_buf) => {
                if read_res.is_err() {
                    break;
                }
                let frame_len = u32::from_le_bytes(len_buf) as usize;
                if frame_len == 0 || frame_len > seeyoumail_proto::MAX_FRAME_LEN {
                    break;
                }
                let mut payload = vec![0u8; frame_len];
                if pipe.read_exact(&mut payload).await.is_err() {
                    break;
                }
                state.touch_activity();

                let req: RpcPacket = match seeyoumail_proto::decode_payload(&payload) {
                    Ok(p) => p,
                    Err(e) => {
                        let resp = RpcPacket::error_response(0, error_codes::PARSE_ERROR, e.to_string());
                        if let Ok(bytes) = seeyoumail_proto::encode_frame(&resp) {
                            let _ = pipe.write_all(&bytes).await;
                        }
                        continue;
                    }
                };

                let id = req.id.unwrap_or(0);
                let method = req.method.clone().unwrap_or_default();
                let params = req.params.clone().unwrap_or(Value::Null);

                let resp = match dispatch_rpc(&method, params, &state).await {
                    Ok(val) => RpcPacket::response(id, val),
                    Err((code, msg)) => RpcPacket::error_response(id, code, msg),
                };

                if let Ok(bytes) = seeyoumail_proto::encode_frame(&resp) {
                    if pipe.write_all(&bytes).await.is_err() {
                        break;
                    }
                    let _ = pipe.flush().await;
                }
            }
            ev_res = rx.recv() => {
                if let Ok(ev) = ev_res {
                    if let Ok(bytes) = seeyoumail_proto::encode_frame(&ev) {
                        if pipe.write_all(&bytes).await.is_err() {
                            break;
                        }
                        let _ = pipe.flush().await;
                    }
                }
            }
        }
    }

    let remaining = state.ui_clients.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
    if remaining == 0 {
        state.shrink_db();
        let _ = trim_working_set();
    }
}

fn parse_params<T: DeserializeOwned>(params: Value) -> Result<T, (i32, String)> {
    serde_json::from_value(params).map_err(|e| (error_codes::INVALID_PARAMS, format!("参数无效: {e}")))
}

async fn dispatch_rpc(
    method: &str,
    params: Value,
    state: &Arc<DaemonState>,
) -> Result<Value, (i32, String)> {
    match method {
        methods::UI_HELLO => {
            let _p: UiHelloParams = parse_params(params)?;
            let config = state.config.lock().unwrap().clone();
            let res = UiHelloResult {
                daemon_pid: std::process::id(),
                daemon_version: env!("CARGO_PKG_VERSION").to_string(),
                data_dir: state.paths.data_dir.to_string_lossy().to_string(),
                portable: state.paths.portable,
                config,
            };
            Ok(serde_json::to_value(res).unwrap())
        }
        methods::UI_HEARTBEAT => {
            let _p: UiHeartbeatParams = parse_params(params)?;
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::UI_CLOSING => {
            let _p: UiClosingParams = parse_params(params)?;
            state.shrink_db();
            let _ = trim_working_set();
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::WINDOW_SHOW_OR_FOCUS => {
            let p: ShowWindowParams = serde_json::from_value(params).unwrap_or_default();
            state.request_ui_window(p.open_message_id, p.compose);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::DAEMON_STATUS => {
            let mem = current_memory_stats().unwrap_or_default();
            let (accounts_total, pending_outbox_count) = {
                let conn = state.db.lock().unwrap();
                let accs = db::list_accounts(&conn).map(|v| v.len()).unwrap_or(0);
                let outbox = db::get_sidebar_counts(&conn)
                    .map(|s| s.outbox_pending.max(0) as usize)
                    .unwrap_or(0);
                (accs, outbox)
            };
            let res = DaemonStatusResult {
                pid: std::process::id(),
                uptime_secs: state.started_at.elapsed().as_secs(),
                working_set_bytes: mem.working_set_bytes,
                private_bytes: mem.private_bytes,
                accounts_total,
                active_idle_count: state.active_idle_count.load(Ordering::Relaxed),
                pending_outbox_count,
                data_dir: state.paths.data_dir.to_string_lossy().to_string(),
                portable: state.paths.portable,
            };
            Ok(serde_json::to_value(res).unwrap())
        }
        methods::DAEMON_SHUTDOWN => {
            state.shutdown_flag.store(true, Ordering::SeqCst);
            state.shutdown_notify.notify_waiters();
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::CONFIG_GET => {
            let cfg = state.config.lock().unwrap().clone();
            Ok(serde_json::to_value(cfg).unwrap())
        }
        methods::CONFIG_UPDATE => {
            let cfg: AppConfig = parse_params(params)?;
            let daemon_exe = std::env::current_exe().unwrap_or_default();
            let _ = set_autostart(cfg.autostart, &daemon_exe);
            save_config(&state.paths.config_path(), &cfg)
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            *state.config.lock().unwrap() = cfg.clone();
            state.notify_db_changed(&["config"], None);
            Ok(serde_json::to_value(cfg).unwrap())
        }
        methods::ACCOUNT_LIST => {
            let conn = state.db.lock().unwrap();
            let list = db::list_accounts(&conn)
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            Ok(serde_json::to_value(list).unwrap())
        }
        methods::ACCOUNT_TEST => {
            let p: AccountTestParams = parse_params(params)?;
            let secret = if let Some(pass) = p.password.clone() {
                pass
            } else if let Some(sid) = p.oauth_session_id.as_deref() {
                let sessions = state.oauth_sessions.lock().unwrap();
                sessions
                    .get(sid)
                    .and_then(|s| s.tokens.as_ref())
                    .map(|t| t.access_token.clone())
                    .ok_or_else(|| (error_codes::AUTH_ERROR, "OAuth 会话尚未完成授权".into()))?
            } else {
                return Err((error_codes::INVALID_PARAMS, "缺少密码/授权码或 OAuth 会话".into()));
            };

            let dummy = AccountSummary {
                id: "test".into(),
                email: p.email.clone(),
                display_name: p.email.clone(),
                provider_id: p.provider_id.clone(),
                auth_type: p.auth_type,
                imap_host: p.imap_host.clone(),
                imap_port: p.imap_port,
                imap_tls: p.imap_tls,
                smtp_host: p.smtp_host.clone(),
                smtp_port: p.smtp_port,
                smtp_tls: p.smtp_tls,
                proxy_mode: p.proxy_mode,
                proxy_url: p.proxy_url.clone(),
                sync_days: 90,
                enabled: true,
                created_at: db::now_unix(),
            };

            let imap_auth = imap::auth_from_secret(p.auth_type, &secret);
            let imap_res = imap::test_imap_login(&dummy, &imap_auth).await;
            let smtp_auth = match p.auth_type {
                AuthType::Password => smtp::SmtpAuth::Password(secret.clone()),
                AuthType::Oauth2 => smtp::SmtpAuth::OAuth2 { access_token: secret },
            };
            let smtp_res = smtp::test_smtp_login(
                &p.smtp_host,
                p.smtp_port,
                p.smtp_tls,
                p.proxy_mode,
                p.proxy_url.as_deref(),
                &p.email,
                &smtp_auth,
            )
            .await;

            let (imap_ok, folders_found, imap_msg) = match imap_res {
                Ok(n) => (true, n, format!("IMAP 正常（发现 {n} 个文件夹）")),
                Err(e) => (false, 0, format!("IMAP 失败: {e}")),
            };
            let (smtp_ok, smtp_msg) = match smtp_res {
                Ok(()) => (true, "SMTP 正常".to_string()),
                Err(e) => (false, format!("SMTP 失败: {e}")),
            };
            let res = AccountTestResult {
                ok: imap_ok && smtp_ok,
                imap_ok,
                smtp_ok,
                message: format!("{imap_msg}；{smtp_msg}"),
                folders_found,
            };
            Ok(serde_json::to_value(res).unwrap())
        }
        methods::ACCOUNT_ADD => {
            let p: AccountAddParams = parse_params(params)?;
            let account_id = uuid::Uuid::new_v4().to_string();
            let secret_ref = format!("acc:{account_id}");

            // Save credential securely in Windows Credential Manager (or DPAPI vault in portable mode)
            match p.auth_type {
                AuthType::Password => {
                    if let Some(pw) = p.password.as_deref() {
                        state
                            .creds
                            .set_secret(&secret_ref, pw)
                            .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
                    }
                }
                AuthType::Oauth2 => {
                    if let Some(sid) = p.oauth_session_id.as_deref() {
                        let session = state.oauth_sessions.lock().unwrap().remove(sid);
                        if let Some(s) = session {
                            if let Some(tokens) = s.tokens {
                                let stored = serde_json::json!({
                                    "client_id": s.client_id,
                                    "client_secret": s.client_secret,
                                    "tokens": tokens
                                });
                                state
                                    .creds
                                    .set_secret(&secret_ref, &stored.to_string())
                                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
                            }
                        }
                    }
                }
            }

            let acc = AccountSummary {
                id: account_id.clone(),
                email: p.email.trim().to_string(),
                display_name: if p.display_name.trim().is_empty() {
                    p.email.trim().to_string()
                } else {
                    p.display_name.trim().to_string()
                },
                provider_id: p.provider_id,
                auth_type: p.auth_type,
                imap_host: p.imap_host,
                imap_port: p.imap_port,
                imap_tls: p.imap_tls,
                smtp_host: p.smtp_host,
                smtp_port: p.smtp_port,
                smtp_tls: p.smtp_tls,
                proxy_mode: p.proxy_mode,
                proxy_url: p.proxy_url,
                sync_days: p.sync_days,
                enabled: !p.skip_verify,
                created_at: db::now_unix(),
            };

            {
                let conn = state.db.lock().unwrap();
                db::upsert_account(&conn, &acc, &secret_ref)
                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
                let _ = db::ensure_folder(&conn, &acc.id, "INBOX", "收件箱", Some("inbox"));
                let _ = db::ensure_folder(&conn, &acc.id, "Sent", "已发送", Some("sent"));
                let _ = db::ensure_folder(&conn, &acc.id, "Trash", "已删除", Some("trash"));
            }
            state.notify_db_changed(&["accounts", "folders"], Some(account_id.clone()));
            if acc.enabled {
                state.trigger_sync.notify_waiters();
            }
            Ok(serde_json::to_value(acc).unwrap())
        }
        methods::ACCOUNT_UPDATE => {
            let p: AccountUpdateParams = parse_params(params)?;
            let conn = state.db.lock().unwrap();
            let Some((mut acc, secret_ref)) = db::get_account(&conn, &p.account_id)
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?
            else {
                return Err((error_codes::NOT_FOUND, "账号不存在".into()));
            };
            if let Some(name) = p.display_name {
                acc.display_name = name;
            }
            if let Some(pm) = p.proxy_mode {
                acc.proxy_mode = pm;
            }
            if p.proxy_url.is_some() {
                acc.proxy_url = p.proxy_url;
            }
            if let Some(days) = p.sync_days {
                acc.sync_days = days;
            }
            if let Some(en) = p.enabled {
                acc.enabled = en;
            }
            if let Some(pw) = p.password.filter(|s| !s.is_empty()) {
                let _ = state.creds.set_secret(&secret_ref, &pw);
            }
            db::upsert_account(&conn, &acc, &secret_ref)
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            drop(conn);
            state.notify_db_changed(&["accounts"], Some(acc.id.clone()));
            Ok(serde_json::to_value(acc).unwrap())
        }
        methods::ACCOUNT_UPDATE_PROXY => {
            let p: AccountUpdateProxyParams = parse_params(params)?;
            let conn = state.db.lock().unwrap();
            conn.execute(
                "UPDATE accounts SET proxy_mode = ?1, proxy_url = ?2 WHERE id = ?3",
                params![p.proxy_mode.as_str(), p.proxy_url, p.account_id],
            )
            .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            drop(conn);
            state.notify_db_changed(&["accounts"], Some(p.account_id));
            state.trigger_sync.notify_waiters();
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::ACCOUNT_REMOVE => {
            let p: AccountIdParams = parse_params(params)?;
            let secret_ref = {
                let conn = state.db.lock().unwrap();
                let sref = db::get_account(&conn, &p.account_id)
                    .ok()
                    .flatten()
                    .map(|(_, s)| s);
                conn.execute("DELETE FROM accounts WHERE id = ?1", params![p.account_id])
                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
                sref
            };
            if let Some(sr) = secret_ref {
                let _ = state.creds.delete_secret(&sr);
            }
            state.notify_db_changed(&["accounts", "folders", "messages"], None);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::OAUTH_START => {
            let p: OAuthStartParams = parse_params(params)?;
            let reg = ProviderRegistry::load_with_override(&state.paths.data_dir);
            let preset = reg
                .by_id(&p.provider_id)
                .ok_or_else(|| (error_codes::INVALID_PARAMS, "不支持的 OAuth 服务商".into()))?;
            let oauth_cfg = preset
                .oauth
                .clone()
                .ok_or_else(|| (error_codes::INVALID_PARAMS, "该服务商未配置 OAuth 端点".into()))?;

            let client_id = if !p.client_id.trim().is_empty() {
                p.client_id.trim().to_string()
            } else if !oauth_cfg.default_client_id.is_empty() {
                oauth_cfg.default_client_id.clone()
            } else {
                return Err((
                    error_codes::INVALID_PARAMS,
                    "请先填写 OAuth Client ID（可在高级选项中配置自有应用）".into(),
                ));
            };

            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| (error_codes::NETWORK_ERROR, format!("绑定本地回调端口失败: {e}")))?;
            let port = listener
                .local_addr()
                .map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?
                .port();
            let redirect_uri = format!("http://127.0.0.1:{port}/oauth/callback");
            let pkce = oauth::generate_pkce_pair();
            let auth_url = oauth::build_authorization_url(
                &oauth_cfg,
                &client_id,
                &redirect_uri,
                &pkce,
                p.email_hint.as_deref(),
            )
            .map_err(|e| (error_codes::INVALID_PARAMS, e.to_string()))?;

            let session_id = uuid::Uuid::new_v4().to_string();
            state.oauth_sessions.lock().unwrap().insert(
                session_id.clone(),
                OAuthSessionState {
                    status: "pending".to_string(),
                    provider_id: p.provider_id.clone(),
                    client_id: client_id.clone(),
                    client_secret: p.client_secret.clone(),
                    tokens: None,
                    error: None,
                    created_at: db::now_unix(),
                },
            );

            // Launch user's default system browser (RFC 8252 Native App flow)
            let _ = open_url_in_browser(&auth_url);

            let bg_state = Arc::clone(state);
            let bg_sid = session_id.clone();
            let token_url = oauth_cfg.token_url.clone();
            let client_secret = p.client_secret.clone();
            let proxy_mode = p.proxy_mode;
            let proxy_url = p.proxy_url.clone();
            let bg_redirect_uri = redirect_uri.clone();
            tokio::spawn(async move {
                let res = async {
                    let code = oauth::wait_for_oauth_callback(
                        listener,
                        &pkce.state,
                        Duration::from_secs(300),
                    )
                    .await?;
                    oauth::exchange_code_for_tokens(
                        &token_url,
                        &client_id,
                        client_secret.as_deref(),
                        &code,
                        &bg_redirect_uri,
                        &pkce.verifier,
                        proxy_mode,
                        proxy_url.as_deref(),
                    )
                    .await
                }
                .await;

                if let Ok(mut map) = bg_state.oauth_sessions.lock() {
                    if let Some(entry) = map.get_mut(&bg_sid) {
                        match res {
                            Ok(tokens) => {
                                entry.status = "completed".to_string();
                                entry.tokens = Some(tokens);
                            }
                            Err(e) => {
                                entry.status = "failed".to_string();
                                entry.error = Some(e.to_string());
                            }
                        }
                    }
                }
            });

            Ok(serde_json::to_value(OAuthStartResult {
                session_id,
                auth_url,
                redirect_uri,
            })
            .unwrap())
        }
        methods::OAUTH_POLL => {
            let p: OAuthPollParams = parse_params(params)?;
            let sessions = state.oauth_sessions.lock().unwrap();
            let Some(s) = sessions.get(&p.session_id) else {
                return Ok(serde_json::to_value(OAuthPollResult {
                    status: "expired".to_string(),
                    email: None,
                    error: Some("授权会话不存在或已过期".into()),
                })
                .unwrap());
            };
            Ok(serde_json::to_value(OAuthPollResult {
                status: s.status.clone(),
                email: None,
                error: s.error.clone(),
            })
            .unwrap())
        }
        methods::SYNC_TRIGGER => {
            let p: SyncTriggerParams = serde_json::from_value(params).unwrap_or_default();
            if let Some(fid) = p.folder_id {
                let bg_state = Arc::clone(state);
                tokio::spawn(async move {
                    if let Err(e) = crate::sync_engine::sync_single_folder(&bg_state, &fid).await {
                        tracing::warn!("On-demand folder sync failed for {fid}: {e}");
                    }
                });
            } else if let Some(aid) = p.account_id {
                let bg_state = Arc::clone(state);
                tokio::spawn(async move {
                    if let Err(e) = crate::sync_engine::sync_account_by_id(&bg_state, &aid).await {
                        tracing::warn!("Single-account sync failed for {aid}: {e}");
                    }
                });
            } else {
                state.trigger_sync.notify_waiters();
            }
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::FOLDER_CREATE => {
            let p: FolderCreateParams = parse_params(params)?;
            let clean_name = p.name.trim();
            if clean_name.is_empty() {
                return Err((error_codes::INVALID_PARAMS, "文件夹名称不能为空".into()));
            }
            if clean_name.chars().count() > 64 {
                return Err((error_codes::INVALID_PARAMS, "文件夹名称不能超过 64 个字符".into()));
            }
            if clean_name.contains('/') || clean_name.contains('\\') || clean_name.chars().any(|c| c.is_control()) {
                return Err((
                    error_codes::INVALID_PARAMS,
                    "文件夹名称不能包含斜杠或控制字符".into(),
                ));
            }

            let (acc, secret_ref) = {
                let conn = state.db.lock().unwrap();
                db::get_account(&conn, &p.account_id)
                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?
                    .ok_or_else(|| (error_codes::NOT_FOUND, "账号不存在".into()))?
            };

            let remote_name = imap::encode_imap_utf7(clean_name);

            {
                let conn = state.db.lock().unwrap();
                let dup: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM folders WHERE account_id = ?1 AND (remote_name = ?2 OR display_name = ?3))",
                        params![acc.id, remote_name, clean_name],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap_or(0)
                    != 0;
                if dup {
                    return Err((error_codes::INVALID_PARAMS, "同名文件夹已存在".into()));
                }
            }

            if acc.enabled && acc.provider_id != "demo" {
                let secret = crate::sync_engine::resolve_secret_or_refresh(state, &acc, &secret_ref)
                    .await
                    .map_err(|e| (error_codes::AUTH_ERROR, e.to_string()))?;
                let auth = imap::auth_from_secret(acc.auth_type, &secret);
                let mut session = imap::connect_and_login(
                    &acc.imap_host,
                    acc.imap_port,
                    acc.imap_tls,
                    acc.proxy_mode,
                    acc.proxy_url.as_deref(),
                    &acc.provider_id,
                    &acc.email,
                    &auth,
                )
                .await
                .map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?;
                let create_res = imap::create_remote_folder(&mut session, &remote_name).await;
                let _ = session.logout().await;
                create_res.map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?;
            }

            let folder_id = {
                let conn = state.db.lock().unwrap();
                db::ensure_folder(&conn, &acc.id, &remote_name, clean_name, None)
                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?
            };
            state.notify_db_changed(&["folders"], Some(acc.id));

            Ok(serde_json::to_value(FolderCreateResult {
                folder_id,
                remote_name,
                display_name: clean_name.to_string(),
            })
            .unwrap())
        }
        methods::FOLDER_RENAME => {
            let p: FolderRenameParams = parse_params(params)?;
            let clean_name = p.new_name.trim();
            if clean_name.is_empty() {
                return Err((error_codes::INVALID_PARAMS, "新文件夹名称不能为空".into()));
            }
            if clean_name.chars().count() > 64 {
                return Err((error_codes::INVALID_PARAMS, "文件夹名称不能超过 64 个字符".into()));
            }
            if clean_name.contains('/') || clean_name.contains('\\') || clean_name.chars().any(|c| c.is_control()) {
                return Err((
                    error_codes::INVALID_PARAMS,
                    "文件夹名称不能包含斜杠或控制字符".into(),
                ));
            }

            let (acc_id, old_remote, role): (String, String, Option<String>) = {
                let conn = state.db.lock().unwrap();
                conn.query_row(
                    "SELECT account_id, remote_name, role FROM folders WHERE id = ?1",
                    params![p.folder_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|_| (error_codes::NOT_FOUND, "文件夹不存在".into()))?
            };

            if role.is_some() {
                return Err((error_codes::INVALID_PARAMS, "系统文件夹不允许重命名".into()));
            }

            // Preserve parent hierarchy prefix if nested (e.g. "Parent/Old" -> "Parent/New")
            let encoded_leaf = imap::encode_imap_utf7(clean_name);
            let new_remote = if let Some(idx) = old_remote.rfind(['/', '.']) {
                format!("{}{}", &old_remote[..=idx], encoded_leaf)
            } else {
                encoded_leaf
            };

            if new_remote == old_remote {
                return Ok(serde_json::to_value(AckResult { ok: true }).unwrap());
            }

            let (acc, secret_ref) = {
                let conn = state.db.lock().unwrap();
                let dup: bool = conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM folders WHERE account_id = ?1 AND remote_name = ?2 AND id != ?3)",
                        params![acc_id, new_remote, p.folder_id],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap_or(0)
                    != 0;
                if dup {
                    return Err((error_codes::INVALID_PARAMS, "目标文件夹名称已存在".into()));
                }
                db::get_account(&conn, &acc_id)
                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?
                    .ok_or_else(|| (error_codes::NOT_FOUND, "账号不存在".into()))?
            };

            if acc.enabled && acc.provider_id != "demo" {
                let secret = crate::sync_engine::resolve_secret_or_refresh(state, &acc, &secret_ref)
                    .await
                    .map_err(|e| (error_codes::AUTH_ERROR, e.to_string()))?;
                let auth = imap::auth_from_secret(acc.auth_type, &secret);
                let mut session = imap::connect_and_login(
                    &acc.imap_host,
                    acc.imap_port,
                    acc.imap_tls,
                    acc.proxy_mode,
                    acc.proxy_url.as_deref(),
                    &acc.provider_id,
                    &acc.email,
                    &auth,
                )
                .await
                .map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?;
                let rename_res = imap::rename_remote_folder(&mut session, &old_remote, &new_remote).await;
                let _ = session.logout().await;
                rename_res.map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?;
            }

            {
                let conn = state.db.lock().unwrap();
                conn.execute(
                    "UPDATE folders SET remote_name = ?1, display_name = ?2 WHERE id = ?3",
                    params![new_remote, clean_name, p.folder_id],
                )
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            }
            state.notify_db_changed(&["folders"], Some(acc.id));
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::FOLDER_DELETE => {
            let p: FolderDeleteParams = parse_params(params)?;
            let (acc_id, remote_name, role): (String, String, Option<String>) = {
                let conn = state.db.lock().unwrap();
                conn.query_row(
                    "SELECT account_id, remote_name, role FROM folders WHERE id = ?1",
                    params![p.folder_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|_| (error_codes::NOT_FOUND, "文件夹不存在".into()))?
            };

            if role.is_some() {
                return Err((error_codes::INVALID_PARAMS, "系统文件夹不允许删除".into()));
            }

            let (acc, secret_ref) = {
                let conn = state.db.lock().unwrap();
                db::get_account(&conn, &acc_id)
                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?
                    .ok_or_else(|| (error_codes::NOT_FOUND, "账号不存在".into()))?
            };

            if acc.enabled && acc.provider_id != "demo" {
                let secret = crate::sync_engine::resolve_secret_or_refresh(state, &acc, &secret_ref)
                    .await
                    .map_err(|e| (error_codes::AUTH_ERROR, e.to_string()))?;
                let auth = imap::auth_from_secret(acc.auth_type, &secret);
                let mut session = imap::connect_and_login(
                    &acc.imap_host,
                    acc.imap_port,
                    acc.imap_tls,
                    acc.proxy_mode,
                    acc.proxy_url.as_deref(),
                    &acc.provider_id,
                    &acc.email,
                    &auth,
                )
                .await
                .map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?;
                let del_res = imap::delete_remote_folder(&mut session, &remote_name).await;
                let _ = session.logout().await;
                del_res.map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?;
            }

            {
                let conn = state.db.lock().unwrap();
                conn.execute("DELETE FROM folders WHERE id = ?1", params![p.folder_id])
                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            }
            state.notify_db_changed(&["folders", "messages"], Some(acc.id));
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::SYNC_FETCH_BODY => {
            let p: FetchBodyParams = parse_params(params)?;
            let ok = crate::sync_engine::fetch_message_body_on_demand(state, &p.message_id)
                .await
                .map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?;
            Ok(serde_json::to_value(AckResult { ok }).unwrap())
        }
        methods::SYNC_DOWNLOAD_ATTACHMENT => {
            let p: DownloadAttachmentParams = parse_params(params)?;
            let path = crate::sync_engine::download_attachment_on_demand(
                state,
                &p.attachment_id,
                p.save_to.as_deref(),
            )
            .await
            .map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?;
            Ok(serde_json::to_value(DownloadAttachmentResult { local_path: path }).unwrap())
        }
        methods::MESSAGE_MARK_READ => {
            let p: MessageIdsFlagParams = parse_params(params)?;
            let val = if p.value { 1 } else { 0 };
            // Group remote targets by account_id -> (acc, secret_ref, folder_remote -> uids)
            let mut by_account: std::collections::HashMap<
                String,
                (AccountSummary, String, std::collections::HashMap<String, Vec<u32>>),
            > = std::collections::HashMap::new();
            {
                let conn = state.db.lock().unwrap();
                for mid in &p.message_ids {
                    let _ = conn.execute(
                        "UPDATE messages SET is_read = ?1 WHERE id = ?2",
                        params![val, mid],
                    );
                    if let Ok((acc_id, folder_remote, uid)) = conn.query_row(
                        "SELECT m.account_id, f.remote_name, m.remote_uid
                         FROM messages m JOIN folders f ON m.folder_id = f.id
                         WHERE m.id = ?1",
                        params![mid],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, i64>(2)? as u32,
                            ))
                        },
                    ) {
                        if uid > 0 && uid < 2_000_000_000 {
                            if let Some(entry) = by_account.get_mut(&acc_id) {
                                entry.2.entry(folder_remote).or_default().push(uid);
                            } else if let Ok(Some((acc, secret_ref))) = db::get_account(&conn, &acc_id) {
                                if acc.enabled && acc.provider_id != "demo" {
                                    let mut folders_map = std::collections::HashMap::new();
                                    folders_map.insert(folder_remote, vec![uid]);
                                    by_account.insert(acc_id, (acc, secret_ref, folders_map));
                                }
                            }
                        }
                    }
                }
            }
            if !by_account.is_empty() {
                let bg_state = Arc::clone(state);
                let add_seen = p.value;
                tokio::spawn(async move {
                    for (acc_id, (acc, secret_ref, folders_map)) in by_account {
                        let secret = match crate::sync_engine::resolve_secret_or_refresh(&bg_state, &acc, &secret_ref).await {
                            Ok(s) => s,
                            Err(_) => {
                                let conn = bg_state.db.lock().unwrap();
                                for (folder_remote, uids) in folders_map {
                                    let _ = db::enqueue_pending_remote_op(&conn, &acc_id, "flag_seen", &folder_remote, None, &uids, add_seen);
                                }
                                continue;
                            }
                        };
                        let auth = imap::auth_from_secret(acc.auth_type, &secret);
                        match imap::connect_and_login(
                            &acc.imap_host,
                            acc.imap_port,
                            acc.imap_tls,
                            acc.proxy_mode,
                            acc.proxy_url.as_deref(),
                            &acc.provider_id,
                            &acc.email,
                            &auth,
                        )
                        .await
                        {
                            Ok(mut session) => {
                                for (folder_remote, uids) in folders_map {
                                    if let Err(e) = imap::update_remote_flags_batch(
                                        &mut session,
                                        &folder_remote,
                                        &uids,
                                        "\\Seen",
                                        add_seen,
                                    )
                                    .await
                                    {
                                        tracing::warn!(
                                            "Remote IMAP \\Seen sync failed for {} ({} uids), queued for retry: {e}",
                                            folder_remote,
                                            uids.len()
                                        );
                                        let conn = bg_state.db.lock().unwrap();
                                        let _ = db::enqueue_pending_remote_op(&conn, &acc_id, "flag_seen", &folder_remote, None, &uids, add_seen);
                                    }
                                }
                                let _ = session.logout().await;
                            }
                            Err(e) => {
                                tracing::warn!(
                                    "Remote IMAP connect failed for \\Seen sync ({}), queued for retry: {e}",
                                    acc.email
                                );
                                let conn = bg_state.db.lock().unwrap();
                                for (folder_remote, uids) in folders_map {
                                    let _ = db::enqueue_pending_remote_op(&conn, &acc_id, "flag_seen", &folder_remote, None, &uids, add_seen);
                                }
                            }
                        }
                    }
                });
            }
            state.notify_db_changed(&["messages", "folders"], None);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::MESSAGE_TOGGLE_STAR => {
            let p: MessageIdsFlagParams = parse_params(params)?;
            let val = if p.value { 1 } else { 0 };
            let mut by_account: std::collections::HashMap<
                String,
                (AccountSummary, String, std::collections::HashMap<String, Vec<u32>>),
            > = std::collections::HashMap::new();
            {
                let conn = state.db.lock().unwrap();
                for mid in &p.message_ids {
                    let _ = conn.execute(
                        "UPDATE messages SET is_starred = ?1 WHERE id = ?2",
                        params![val, mid],
                    );
                    if let Ok((acc_id, folder_remote, uid)) = conn.query_row(
                        "SELECT m.account_id, f.remote_name, m.remote_uid
                         FROM messages m JOIN folders f ON m.folder_id = f.id
                         WHERE m.id = ?1",
                        params![mid],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, i64>(2)? as u32,
                            ))
                        },
                    ) {
                        if uid > 0 && uid < 2_000_000_000 {
                            if let Some(entry) = by_account.get_mut(&acc_id) {
                                entry.2.entry(folder_remote).or_default().push(uid);
                            } else if let Ok(Some((acc, secret_ref))) = db::get_account(&conn, &acc_id) {
                                if acc.enabled && acc.provider_id != "demo" {
                                    let mut folders_map = std::collections::HashMap::new();
                                    folders_map.insert(folder_remote, vec![uid]);
                                    by_account.insert(acc_id, (acc, secret_ref, folders_map));
                                }
                            }
                        }
                    }
                }
            }
            if !by_account.is_empty() {
                let bg_state = Arc::clone(state);
                let add_flag = p.value;
                tokio::spawn(async move {
                    for (acc_id, (acc, secret_ref, folders_map)) in by_account {
                        let secret = match crate::sync_engine::resolve_secret_or_refresh(&bg_state, &acc, &secret_ref).await {
                            Ok(s) => s,
                            Err(_) => {
                                let conn = bg_state.db.lock().unwrap();
                                for (folder_remote, uids) in folders_map {
                                    let _ = db::enqueue_pending_remote_op(&conn, &acc_id, "flag_starred", &folder_remote, None, &uids, add_flag);
                                }
                                continue;
                            }
                        };
                        let auth = imap::auth_from_secret(acc.auth_type, &secret);
                        match imap::connect_and_login(
                            &acc.imap_host,
                            acc.imap_port,
                            acc.imap_tls,
                            acc.proxy_mode,
                            acc.proxy_url.as_deref(),
                            &acc.provider_id,
                            &acc.email,
                            &auth,
                        )
                        .await
                        {
                            Ok(mut session) => {
                                for (folder_remote, uids) in folders_map {
                                    if let Err(e) = imap::update_remote_flags_batch(
                                        &mut session,
                                        &folder_remote,
                                        &uids,
                                        "\\Flagged",
                                        add_flag,
                                    )
                                    .await
                                    {
                                        tracing::warn!(
                                            "Remote IMAP \\Flagged sync failed for {}, queued for retry: {e}",
                                            folder_remote
                                        );
                                        let conn = bg_state.db.lock().unwrap();
                                        let _ = db::enqueue_pending_remote_op(&conn, &acc_id, "flag_starred", &folder_remote, None, &uids, add_flag);
                                    }
                                }
                                let _ = session.logout().await;
                            }
                            Err(_) => {
                                let conn = bg_state.db.lock().unwrap();
                                for (folder_remote, uids) in folders_map {
                                    let _ = db::enqueue_pending_remote_op(&conn, &acc_id, "flag_starred", &folder_remote, None, &uids, add_flag);
                                }
                            }
                        }
                    }
                });
            }
            state.notify_db_changed(&["messages"], None);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::MESSAGE_SET_ASIDE => {
            let p: MessageSetAsideParams = parse_params(params)?;
            let aside_at = if p.is_set_aside {
                Some(db::now_unix())
            } else {
                None
            };
            {
                let conn = state.db.lock().unwrap();
                conn.execute(
                    "UPDATE messages SET is_set_aside = ?1, set_aside_at = ?2, set_aside_note = ?3 WHERE id = ?4",
                    params![if p.is_set_aside { 1 } else { 0 }, aside_at, p.note, p.message_id],
                )
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            }
            state.notify_db_changed(&["messages"], None);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::MESSAGE_MOVE => {
            let p: MessageMoveParams = parse_params(params)?;
            let mut move_batches: std::collections::HashMap<
                String,
                (AccountSummary, String, std::collections::HashMap<(String, String), Vec<u32>>),
            > = std::collections::HashMap::new();
            {
                let conn = state.db.lock().unwrap();
                let dst_remote: Option<String> = conn
                    .query_row(
                        "SELECT remote_name FROM folders WHERE id = ?1",
                        params![p.target_folder_id],
                        |r| r.get(0),
                    )
                    .ok();
                for mid in &p.message_ids {
                    if let Some(dst) = dst_remote.as_deref() {
                        if let Ok((acc_id, src_remote, uid)) = conn.query_row(
                            "SELECT m.account_id, f.remote_name, m.remote_uid
                             FROM messages m JOIN folders f ON m.folder_id = f.id
                             WHERE m.id = ?1",
                            params![mid],
                            |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, i64>(2)? as u32,
                                ))
                            },
                        ) {
                            if uid > 0 && uid < 2_000_000_000 && src_remote != dst {
                                if let Some(entry) = move_batches.get_mut(&acc_id) {
                                    entry.2.entry((src_remote, dst.to_string())).or_default().push(uid);
                                } else if let Ok(Some((acc, secret_ref))) = db::get_account(&conn, &acc_id) {
                                    if acc.enabled && acc.provider_id != "demo" {
                                        let mut m = std::collections::HashMap::new();
                                        m.insert((src_remote, dst.to_string()), vec![uid]);
                                        move_batches.insert(acc_id, (acc, secret_ref, m));
                                    }
                                }
                            }
                        }
                    }
                    let _ = conn.execute(
                        "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
                        params![p.target_folder_id, mid],
                    );
                }
            }
            if !move_batches.is_empty() {
                let bg_state = Arc::clone(state);
                tokio::spawn(async move {
                    for (_acc_id, (acc, secret_ref, pairs)) in move_batches {
                        if let Ok(secret) =
                            crate::sync_engine::resolve_secret_or_refresh(&bg_state, &acc, &secret_ref).await
                        {
                            let auth = imap::auth_from_secret(acc.auth_type, &secret);
                            if let Ok(mut session) = imap::connect_and_login(
                                &acc.imap_host,
                                acc.imap_port,
                                acc.imap_tls,
                                acc.proxy_mode,
                                acc.proxy_url.as_deref(),
                                &acc.provider_id,
                                &acc.email,
                                &auth,
                            )
                            .await
                            {
                                for ((src, dst), uids) in pairs {
                                    if let Err(e) = imap::move_remote_messages_batch(&mut session, &src, &dst, &uids).await {
                                        tracing::warn!("Remote IMAP move {src} -> {dst} failed: {e}");
                                    }
                                }
                                let _ = session.logout().await;
                            }
                        }
                    }
                });
            }
            state.notify_db_changed(&["messages", "folders"], None);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::MESSAGE_DELETE => {
            let p: MessageDeleteParams = parse_params(params)?;
            let sync_remote = p.permanent
                && p.sync_remote
                    .unwrap_or_else(|| state.config.lock().unwrap().sync_delete_remote);
            let mut remote_targets: Vec<(AccountSummary, String, String, u32)> = Vec::new();
            let mut trash_move_batches: std::collections::HashMap<
                String,
                (AccountSummary, String, std::collections::HashMap<(String, String), Vec<u32>>),
            > = std::collections::HashMap::new();
            {
                let conn = state.db.lock().unwrap();
                for mid in &p.message_ids {
                    if p.permanent {
                        if sync_remote {
                            if let Ok((acc_id, folder_remote, uid)) = conn.query_row(
                                "SELECT m.account_id, f.remote_name, m.remote_uid
                                 FROM messages m JOIN folders f ON m.folder_id = f.id
                                 WHERE m.id = ?1",
                                params![mid],
                                |r| {
                                    Ok((
                                        r.get::<_, String>(0)?,
                                        r.get::<_, String>(1)?,
                                        r.get::<_, i64>(2)? as u32,
                                    ))
                                },
                            ) {
                                if let Ok(Some((acc, secret_ref))) = db::get_account(&conn, &acc_id) {
                                    if acc.enabled && acc.provider_id != "demo" && uid > 0 && uid < 2_000_000_000 {
                                        remote_targets.push((acc, secret_ref, folder_remote, uid));
                                    }
                                }
                            }
                        }
                        let _ = conn.execute("DELETE FROM messages WHERE id = ?1", params![mid]);
                    } else {
                        let msg_info = conn
                            .query_row(
                                "SELECT m.account_id, f.remote_name, m.remote_uid
                                 FROM messages m JOIN folders f ON m.folder_id = f.id
                                 WHERE m.id = ?1",
                                params![mid],
                                |r| {
                                    Ok((
                                        r.get::<_, String>(0)?,
                                        r.get::<_, String>(1)?,
                                        r.get::<_, i64>(2)? as u32,
                                    ))
                                },
                            )
                            .ok();
                        let trash_folder: Option<(String, String)> = conn
                            .query_row(
                                "SELECT f.id, f.remote_name FROM folders f JOIN messages m ON m.account_id = f.account_id
                                 WHERE m.id = ?1 AND f.role = 'trash'
                                 ORDER BY CASE WHEN f.remote_name != 'Trash' THEN 0 ELSE 1 END, f.last_synced_uid DESC
                                 LIMIT 1",
                                params![mid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .ok();
                        if let Some((tid, trash_remote)) = trash_folder {
                            if let Some((acc_id, src_remote, uid)) = msg_info {
                                if uid > 0 && uid < 2_000_000_000 && src_remote != trash_remote {
                                    if let Some(entry) = trash_move_batches.get_mut(&acc_id) {
                                        entry.2.entry((src_remote, trash_remote)).or_default().push(uid);
                                    } else if let Ok(Some((acc, secret_ref))) = db::get_account(&conn, &acc_id) {
                                        if acc.enabled && acc.provider_id != "demo" {
                                            let mut m = std::collections::HashMap::new();
                                            m.insert((src_remote, trash_remote), vec![uid]);
                                            trash_move_batches.insert(acc_id, (acc, secret_ref, m));
                                        }
                                    }
                                }
                            }
                            let _ = conn.execute(
                                "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
                                params![tid, mid],
                            );
                        } else {
                            let _ = conn.execute("DELETE FROM messages WHERE id = ?1", params![mid]);
                        }
                    }
                }
            }
            if !trash_move_batches.is_empty() {
                let bg_state = Arc::clone(state);
                tokio::spawn(async move {
                    for (acc_id, (acc, secret_ref, pairs)) in trash_move_batches {
                        let secret = match crate::sync_engine::resolve_secret_or_refresh(&bg_state, &acc, &secret_ref).await {
                            Ok(s) => s,
                            Err(_) => {
                                let conn = bg_state.db.lock().unwrap();
                                for ((src, dst), uids) in pairs {
                                    let _ = db::enqueue_pending_remote_op(&conn, &acc_id, "move_trash", &src, Some(&dst), &uids, false);
                                }
                                continue;
                            }
                        };
                        let auth = imap::auth_from_secret(acc.auth_type, &secret);
                        match imap::connect_and_login(
                            &acc.imap_host,
                            acc.imap_port,
                            acc.imap_tls,
                            acc.proxy_mode,
                            acc.proxy_url.as_deref(),
                            &acc.provider_id,
                            &acc.email,
                            &auth,
                        )
                        .await
                        {
                            Ok(mut session) => {
                                for ((src, dst), uids) in pairs {
                                    if let Err(e) = imap::move_remote_messages_batch(&mut session, &src, &dst, &uids).await {
                                        tracing::warn!("Remote IMAP move-to-trash {src} -> {dst} failed, queued for retry: {e}");
                                        let conn = bg_state.db.lock().unwrap();
                                        let _ = db::enqueue_pending_remote_op(&conn, &acc_id, "move_trash", &src, Some(&dst), &uids, false);
                                    }
                                }
                                let _ = session.logout().await;
                            }
                            Err(_) => {
                                let conn = bg_state.db.lock().unwrap();
                                for ((src, dst), uids) in pairs {
                                    let _ = db::enqueue_pending_remote_op(&conn, &acc_id, "move_trash", &src, Some(&dst), &uids, false);
                                }
                            }
                        }
                    }
                });
            }
            if !remote_targets.is_empty() {
                let bg_state = Arc::clone(state);
                tokio::spawn(async move {
                    for (acc, secret_ref, folder_remote, uid) in remote_targets {
                        let secret = match crate::sync_engine::resolve_secret_or_refresh(&bg_state, &acc, &secret_ref).await {
                            Ok(s) => s,
                            Err(_) => {
                                let conn = bg_state.db.lock().unwrap();
                                let _ = db::enqueue_pending_remote_op(&conn, &acc.id, "delete_perm", &folder_remote, None, &[uid], false);
                                continue;
                            }
                        };
                        let auth = imap::auth_from_secret(acc.auth_type, &secret);
                        match imap::connect_and_login(
                            &acc.imap_host,
                            acc.imap_port,
                            acc.imap_tls,
                            acc.proxy_mode,
                            acc.proxy_url.as_deref(),
                            &acc.provider_id,
                            &acc.email,
                            &auth,
                        )
                        .await
                        {
                            Ok(mut session) => {
                                if let Err(e) = imap::delete_remote_message(&mut session, &folder_remote, uid).await {
                                    tracing::warn!("Remote IMAP delete failed for uid={uid}, queued for retry: {e}");
                                    let conn = bg_state.db.lock().unwrap();
                                    let _ = db::enqueue_pending_remote_op(&conn, &acc.id, "delete_perm", &folder_remote, None, &[uid], false);
                                }
                                let _ = session.logout().await;
                            }
                            Err(_) => {
                                let conn = bg_state.db.lock().unwrap();
                                let _ = db::enqueue_pending_remote_op(&conn, &acc.id, "delete_perm", &folder_remote, None, &[uid], false);
                            }
                        }
                    }
                });
            }
            state.notify_db_changed(&["messages", "folders"], None);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::SENDER_TRUST => {
            let p: SenderTrustParams = parse_params(params)?;
            {
                let conn = state.db.lock().unwrap();
                db::set_sender_trust(&conn, &p.match_type, &p.match_value, p.trust)
                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            }
            state.notify_db_changed(&["trusted_senders"], None);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::DRAFT_SAVE => {
            let p: DraftSaveParams = parse_params(params)?;
            let draft_id = p.draft_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let now = db::now_unix();
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO drafts (
                    id, account_id, to_json, cc_json, bcc_json, subject,
                    html_body, text_body, in_reply_to, references_hdr, attachments_json, updated_at
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
                ON CONFLICT(id) DO UPDATE SET
                    account_id = excluded.account_id,
                    to_json = excluded.to_json,
                    cc_json = excluded.cc_json,
                    bcc_json = excluded.bcc_json,
                    subject = excluded.subject,
                    html_body = excluded.html_body,
                    text_body = excluded.text_body,
                    in_reply_to = excluded.in_reply_to,
                    references_hdr = excluded.references_hdr,
                    attachments_json = excluded.attachments_json,
                    updated_at = excluded.updated_at",
                params![
                    draft_id,
                    p.account_id,
                    serde_json::to_string(&p.to).unwrap_or_else(|_| "[]".into()),
                    serde_json::to_string(&p.cc).unwrap_or_else(|_| "[]".into()),
                    serde_json::to_string(&p.bcc).unwrap_or_else(|_| "[]".into()),
                    p.subject,
                    p.html_body,
                    p.text_body,
                    p.in_reply_to,
                    p.references,
                    serde_json::to_string(&p.attachments).unwrap_or_else(|_| "[]".into()),
                    now
                ],
            )
            .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            drop(conn);
            state.notify_db_changed(&["drafts"], Some(p.account_id.clone()));

            // Optionally mirror saved draft to remote IMAP Drafts folder (replacing any previous remote copy)
            if p.sync_remote
                .unwrap_or_else(|| state.config.lock().unwrap().sync_drafts_remote)
            {
                let (maybe_acc, prev_remote) = {
                    let conn = state.db.lock().unwrap();
                    let acc_pair = db::get_account(&conn, &p.account_id).ok().flatten();
                    let prev: Option<(u32, String)> = conn
                        .query_row(
                            "SELECT remote_draft_uid, remote_draft_folder FROM drafts WHERE id = ?1",
                            params![draft_id],
                            |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?)),
                        )
                        .ok()
                        .and_then(|(u, f)| match (u, f) {
                            (Some(uid), Some(folder)) if uid > 0 => Some((uid as u32, folder)),
                            _ => None,
                        });
                    (acc_pair, prev)
                };
                if let Some((acc, secret_ref)) = maybe_acc {
                    if acc.enabled {
                        let bg_state = Arc::clone(state);
                        let bg_draft_id = draft_id.clone();
                        let draft_to = p.to.clone();
                        let draft_cc = p.cc.clone();
                        let draft_bcc = p.bcc.clone();
                        let draft_subject = p.subject.clone();
                        let draft_html = p.html_body.clone();
                        let draft_text = p.text_body.clone();
                        let draft_in_reply_to = p.in_reply_to.clone();
                        let draft_refs = p.references.clone();
                        let draft_atts = p.attachments.clone();
                        tokio::spawn(async move {
                            if let Ok((_, raw)) = smtp::build_rfc5322_message(
                                &acc.display_name,
                                &acc.email,
                                &draft_to,
                                &draft_cc,
                                &draft_bcc,
                                &draft_subject,
                                &draft_html,
                                &draft_text,
                                draft_in_reply_to.as_deref(),
                                draft_refs.as_deref(),
                                &draft_atts,
                            ) {
                                if let Ok(secret) =
                                    crate::sync_engine::resolve_secret_or_refresh(&bg_state, &acc, &secret_ref).await
                                {
                                    let auth = imap::auth_from_secret(acc.auth_type, &secret);
                                    if let Ok(mut session) = imap::connect_and_login(
                                        &acc.imap_host,
                                        acc.imap_port,
                                        acc.imap_tls,
                                        acc.proxy_mode,
                                        acc.proxy_url.as_deref(),
                                        &acc.provider_id,
                                        &acc.email,
                                        &auth,
                                    )
                                    .await
                                    {
                                        // Delete previous remote draft copy before appending updated one
                                        if let Some((old_uid, old_folder)) = prev_remote {
                                            if let Err(e) = imap::delete_remote_message(&mut session, &old_folder, old_uid).await {
                                                tracing::warn!("Failed to replace old remote draft uid={old_uid}, queued: {e}");
                                                let conn = bg_state.db.lock().unwrap();
                                                let _ = db::enqueue_pending_remote_op(&conn, &acc.id, "delete_draft", &old_folder, None, &[old_uid], false);
                                            }
                                        }
                                        let draft_folder = imap::discover_folders(&mut session)
                                            .await
                                            .ok()
                                            .and_then(|fs| {
                                                fs.into_iter()
                                                    .find(|f| f.role.as_deref() == Some("drafts"))
                                                    .map(|f| f.remote_name)
                                            })
                                            .unwrap_or_else(|| "Drafts".to_string());
                                        match imap::append_draft_message(&mut session, &draft_folder, &raw).await {
                                            Ok(Some(new_uid)) => {
                                                let conn = bg_state.db.lock().unwrap();
                                                let _ = conn.execute(
                                                    "UPDATE drafts SET remote_draft_uid = ?1, remote_draft_folder = ?2 WHERE id = ?3",
                                                    params![new_uid as i64, draft_folder, bg_draft_id],
                                                );
                                            }
                                            Ok(None) => {}
                                            Err(e) => {
                                                tracing::warn!("Remote draft sync failed: {e}");
                                            }
                                        }
                                        let _ = session.logout().await;
                                    }
                                }
                            }
                        });
                    }
                }
            }

            Ok(serde_json::to_value(DraftSaveResult { draft_id, updated_at: now }).unwrap())
        }
        methods::DRAFT_DELETE => {
            let p: DraftDeleteParams = parse_params(params)?;
            let remote_draft: Option<(AccountSummary, String, String, u32)> = {
                let conn = state.db.lock().unwrap();
                let info: Option<(String, Option<i64>, Option<String>)> = conn
                    .query_row(
                        "SELECT account_id, remote_draft_uid, remote_draft_folder FROM drafts WHERE id = ?1",
                        params![p.draft_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .ok();
                let _ = conn.execute("DELETE FROM drafts WHERE id = ?1", params![p.draft_id]);
                info.and_then(|(acc_id, uid, folder)| match (uid, folder) {
                    (Some(u), Some(f)) if u > 0 => db::get_account(&conn, &acc_id)
                        .ok()
                        .flatten()
                        .filter(|(a, _)| a.enabled && a.provider_id != "demo")
                        .map(|(a, sref)| (a, sref, f, u as u32)),
                    _ => None,
                })
            };
            if let Some((acc, secret_ref, draft_folder, draft_uid)) = remote_draft {
                let bg_state = Arc::clone(state);
                tokio::spawn(async move {
                    let secret = match crate::sync_engine::resolve_secret_or_refresh(&bg_state, &acc, &secret_ref).await {
                        Ok(s) => s,
                        Err(_) => {
                            let conn = bg_state.db.lock().unwrap();
                            let _ = db::enqueue_pending_remote_op(&conn, &acc.id, "delete_draft", &draft_folder, None, &[draft_uid], false);
                            return;
                        }
                    };
                    let auth = imap::auth_from_secret(acc.auth_type, &secret);
                    match imap::connect_and_login(
                        &acc.imap_host,
                        acc.imap_port,
                        acc.imap_tls,
                        acc.proxy_mode,
                        acc.proxy_url.as_deref(),
                        &acc.provider_id,
                        &acc.email,
                        &auth,
                    )
                    .await
                    {
                        Ok(mut session) => {
                            if let Err(e) = imap::delete_remote_message(&mut session, &draft_folder, draft_uid).await {
                                tracing::warn!("Remote draft delete failed for uid={draft_uid}, queued: {e}");
                                let conn = bg_state.db.lock().unwrap();
                                let _ = db::enqueue_pending_remote_op(&conn, &acc.id, "delete_draft", &draft_folder, None, &[draft_uid], false);
                            }
                            let _ = session.logout().await;
                        }
                        Err(_) => {
                            let conn = bg_state.db.lock().unwrap();
                            let _ = db::enqueue_pending_remote_op(&conn, &acc.id, "delete_draft", &draft_folder, None, &[draft_uid], false);
                        }
                    }
                });
            }
            state.notify_db_changed(&["drafts"], None);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::OUTBOX_ENQUEUE => {
            let p: OutboxEnqueueParams = parse_params(params)?;
            let undo_secs = p
                .undo_secs_override
                .unwrap_or_else(|| state.config.lock().unwrap().undo_send_secs);

            let acc = {
                let conn = state.db.lock().unwrap();
                db::get_account(&conn, &p.account_id)
                    .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?
                    .map(|(a, _)| a)
                    .ok_or_else(|| (error_codes::NOT_FOUND, "发信账号不存在".into()))?
            };

            let (msg_id_key, raw_rfc5322) = smtp::build_rfc5322_message(
                &acc.display_name,
                &acc.email,
                &p.to,
                &p.cc,
                &p.bcc,
                &p.subject,
                &p.html_body,
                &p.text_body,
                p.in_reply_to.as_deref(),
                p.references.as_deref(),
                &p.attachments,
            )
            .map_err(|e| (error_codes::INVALID_PARAMS, e.to_string()))?;

            let blob_rel = state
                .blobs
                .put_bytes(&raw_rfc5322, "eml")
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;

            let mut all_rcpts = p.to.clone();
            all_rcpts.extend(p.cc.clone());
            all_rcpts.extend(p.bcc.clone());

            let outbox_id = uuid::Uuid::new_v4().to_string();
            let now = db::now_unix();
            let send_after_at = now + undo_secs as i64;
            let status = if undo_secs > 0 {
                "pending_undo"
            } else {
                "queued"
            };

            {
                let conn = state.db.lock().unwrap();
                conn.execute(
                    "INSERT INTO outbox_queue (
                        id, account_id, idempotency_key, raw_rfc5322_blob, recipients_json,
                        draft_id, status, send_after_at, retry_count, created_at
                    ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,0,?9)",
                    params![
                        outbox_id,
                        p.account_id,
                        msg_id_key,
                        blob_rel,
                        serde_json::to_string(&all_rcpts).unwrap_or_else(|_| "[]".into()),
                        p.draft_id,
                        status,
                        send_after_at,
                        now
                    ],
                )
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            }

            let _ = state.event_tx.send(RpcPacket::event(
                events::OUTBOX_STATUS,
                json!(OutboxStatusEvent {
                    outbox_id: outbox_id.clone(),
                    account_id: p.account_id,
                    status: status.to_string(),
                    retry_count: 0,
                    last_error: None,
                }),
            ));
            state.notify_db_changed(&["outbox_queue"], None);

            Ok(serde_json::to_value(OutboxEnqueueResult {
                outbox_id,
                idempotency_key: msg_id_key,
                send_after_at,
                undo_secs,
            })
            .unwrap())
        }
        methods::OUTBOX_UNDO => {
            let p: OutboxIdParams = parse_params(params)?;
            let mut cancelled = false;
            let mut draft_id = None;
            {
                let conn = state.db.lock().unwrap();
                if let Ok(Some(did)) = conn
                    .query_row(
                        "SELECT draft_id FROM outbox_queue WHERE id = ?1 AND status = 'pending_undo'",
                        params![p.outbox_id],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .map(Some)
                {
                    let updated = conn
                        .execute(
                            "UPDATE outbox_queue SET status = 'cancelled' WHERE id = ?1 AND status = 'pending_undo'",
                            params![p.outbox_id],
                        )
                        .unwrap_or(0);
                    if updated > 0 {
                        cancelled = true;
                        draft_id = did;
                    }
                }
            }
            if cancelled {
                state.notify_db_changed(&["outbox_queue"], None);
            }
            Ok(serde_json::to_value(OutboxUndoResult { cancelled, draft_id }).unwrap())
        }
        methods::OUTBOX_RETRY => {
            let p: OutboxIdParams = parse_params(params)?;
            {
                let conn = state.db.lock().unwrap();
                let _ = conn.execute(
                    "UPDATE outbox_queue SET status = 'queued', send_after_at = ?1 WHERE id = ?2",
                    params![db::now_unix(), p.outbox_id],
                );
            }
            state.notify_db_changed(&["outbox_queue"], None);
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        methods::EXPORT_EML => {
            let p: ExportEmlParams = parse_params(params)?;
            let conn = state.db.lock().unwrap();
            let res = export::export_messages_eml(
                &conn,
                &state.blobs,
                &p.message_ids,
                Path::new(&p.target_dir),
                p.as_zip,
                p.zip_path.as_deref().map(Path::new),
            )
            .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            Ok(serde_json::to_value(res).unwrap())
        }
        methods::UPDATE_CHECK => {
            let (repo, proxy_mode, proxy_url) = {
                let cfg = state.config.lock().unwrap();
                (cfg.update_repo.clone(), seeyoumail_proto::ProxyMode::System, None::<String>)
            };
            let res = updater::check_github_update(
                &repo,
                env!("CARGO_PKG_VERSION"),
                proxy_mode,
                proxy_url.as_deref(),
            )
            .await
            .map_err(|e| (error_codes::NETWORK_ERROR, e.to_string()))?;
            Ok(serde_json::to_value(res).unwrap())
        }
        methods::CONTACTS_DIRECTORY_LIST => {
            let conn = state.db.lock().unwrap();
            let dirs = db::list_account_directories(&conn)
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            Ok(serde_json::to_value(dirs).unwrap())
        }
        methods::CONTACTS_SYNC => {
            let p: ContactsSyncParams = serde_json::from_value(params).unwrap_or_default();
            let targets: Vec<(AccountSummary, String)> = {
                let conn = state.db.lock().unwrap();
                if let Some(aid) = p.account_id.as_deref() {
                    db::get_account(&conn, aid)
                        .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?
                        .into_iter()
                        .filter(|(a, _)| a.enabled && a.provider_id != "demo")
                        .collect()
                } else {
                    db::list_accounts(&conn)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|a| a.enabled && a.provider_id != "demo")
                        .filter_map(|a| db::get_account(&conn, &a.id).ok().flatten())
                        .collect()
                }
            };

            let mut synced_accounts = 0usize;
            let mut total_contacts = 0usize;
            let mut notes: Vec<String> = Vec::new();

            for (acc, secret_ref) in targets {
                let secret = match crate::sync_engine::resolve_secret_or_refresh(state, &acc, &secret_ref).await {
                    Ok(s) => s,
                    Err(e) => {
                        notes.push(format!("{}: 凭据无效 ({e})", acc.email));
                        continue;
                    }
                };
                match carddav::discover_and_fetch_contacts(&acc, &secret).await {
                    Ok(list) => {
                        let conn = state.db.lock().unwrap();
                        let count = db::replace_carddav_contacts(&conn, &acc.id, &list).unwrap_or(0);
                        synced_accounts += 1;
                        total_contacts += count;
                    }
                    Err(e) => {
                        tracing::info!("CardDAV sync skipped for {}: {e}", acc.email);
                        notes.push(format!("{} 未开放 CardDAV（已保留同域名往来聚合）", acc.email));
                    }
                }
            }

            if synced_accounts > 0 {
                state.notify_db_changed(&["directory_contacts"], None);
            }

            let message = if synced_accounts > 0 {
                format!("已同步 {synced_accounts} 个邮箱的远端通讯录，共 {total_contacts} 位联系人")
            } else if !notes.is_empty() {
                notes.join("；")
            } else {
                "暂无可同步的启用邮箱账号".to_string()
            };

            Ok(serde_json::to_value(ContactsSyncResult {
                synced_accounts,
                total_contacts,
                message,
            })
            .unwrap())
        }
        methods::NOTIFY_TEST => {
            let notifier = state
                .notifier
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| (error_codes::INTERNAL_ERROR, "通知模块尚未初始化".into()))?;
            let cfg_theme = {
                let cfg = state.config.lock().unwrap();
                seeyoumail_platform::NotificationTheme {
                    theme: cfg.theme.clone(),
                    glass_style: cfg.glass_style.clone(),
                    glass_intensity: cfg.glass_intensity,
                }
            };
            notifier
                .show(&seeyoumail_platform::MailNotification {
                    message_id: "test-notification".to_string(),
                    original_folder_id: Some("test-inbox".to_string()),
                    sender: "SeeYouMail 安全中心".to_string(),
                    subject: "登录验证码与主题通知预览".to_string(),
                    body_preview: "这是一条预览通知，用于查看当前外观主题、玻璃风格与磨砂浓度下的卡片效果。".to_string(),
                    otp_code: Some("849201".to_string()),
                    theme: cfg_theme,
                    is_test: true,
                })
                .map_err(|e| (error_codes::INTERNAL_ERROR, e.to_string()))?;
            Ok(serde_json::to_value(AckResult { ok: true }).unwrap())
        }
        _ => Err((error_codes::METHOD_NOT_FOUND, format!("未知方法: {method}"))),
    }
}
