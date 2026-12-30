use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::params;
use seeyoumail_core::{
    db, imap, mime, oauth, providers::ProviderRegistry, smtp, CoreError, Result,
};
use seeyoumail_platform::{
    set_clipboard_text, trim_working_set, MailNotification, NotificationTheme,
};
use seeyoumail_proto::{
    events, AccountSummary, AuthType, NewMailEvent, OtpDetectedEvent, OutboxStatusEvent, RpcPacket,
    SyncProgressEvent,
};
use serde_json::json;

use crate::state::DaemonState;

/// Exponential retry backoff schedule per spec: 10s -> 30s -> 2m -> 5m -> 15m
const RETRY_BACKOFF_SECS: &[i64] = &[10, 30, 120, 300, 900];

/// Main background coordinator loop running on the daemon's single async thread.
/// Dynamically respects `config.sync_mode`:
/// - `poll_180`: 3-minute polling (lowest power & traffic)
/// - `poll_30`:  30-second polling (fast & rock-solid, default)
/// - `idle_push`: IMAP IDLE push for INBOX (~1-2s latency) + 3-minute fallback polling
pub async fn run_background_loop(state: Arc<DaemonState>) {
    let mut outbox_tick = tokio::time::interval(Duration::from_secs(2));
    let mut check_tick = tokio::time::interval(Duration::from_secs(5));
    let mut last_sync_at = std::time::Instant::now();
    let mut idle_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let mut idle_active = false;
    let mut idle_account_sig = String::new();

    loop {
        if state.shutdown_flag.load(Ordering::SeqCst) {
            for t in idle_tasks.drain(..) {
                t.abort();
            }
            break;
        }
        tokio::select! {
            _ = outbox_tick.tick() => {
                process_due_outbox(&state).await;
            }
            _ = check_tick.tick() => {
                let mode = state.config.lock().unwrap().sync_mode.clone();
                let want_idle = mode == "idle_push";
                let poll_secs = match mode.as_str() {
                    "poll_30" => 30,
                    _ => 180,
                };

                // Manage IMAP IDLE watcher tasks dynamically when mode or enabled accounts change
                let enabled_ids: Vec<String> = if want_idle {
                    let conn = state.db.lock().unwrap();
                    db::list_accounts(&conn)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|a| a.enabled)
                        .map(|a| a.id)
                        .collect()
                } else {
                    Vec::new()
                };
                let sig = enabled_ids.join(",");

                if want_idle != idle_active || (want_idle && sig != idle_account_sig) {
                    for t in idle_tasks.drain(..) {
                        t.abort();
                    }
                    idle_active = want_idle;
                    idle_account_sig = sig;
                    if want_idle {
                        for acc_id in enabled_ids {
                            let bg = Arc::clone(&state);
                            idle_tasks.push(tokio::spawn(run_idle_watcher(bg, acc_id)));
                        }
                    }
                }

                if last_sync_at.elapsed() >= Duration::from_secs(poll_secs) {
                    last_sync_at = std::time::Instant::now();
                    sync_all_enabled_accounts(&state).await;
                }
            }
            _ = state.trigger_sync.notified() => {
                last_sync_at = std::time::Instant::now();
                sync_all_enabled_accounts(&state).await;
            }
        }
    }
}

/// Maintain an IMAP IDLE connection on INBOX for near-instant (~1-2s) new mail notifications.
/// Automatically refreshes every 10 minutes and reconnects with backoff on proxy/network drops.
async fn run_idle_watcher(state: Arc<DaemonState>, account_id: String) {
    let mut backoff_secs = 10u64;
    loop {
        if state.shutdown_flag.load(Ordering::SeqCst) {
            break;
        }
        let mode = state.config.lock().unwrap().sync_mode.clone();
        if mode != "idle_push" {
            break;
        }

        let maybe_acc = {
            let conn = state.db.lock().unwrap();
            db::get_account(&conn, &account_id).ok().flatten()
        };
        let Some((acc, secret_ref)) = maybe_acc else {
            break;
        };
        if !acc.enabled {
            break;
        }
        let Ok(Some(secret)) = state.creds.get_secret(&secret_ref) else {
            tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
            backoff_secs = (backoff_secs * 2).min(60);
            continue;
        };

        let auth = imap::auth_from_secret(acc.auth_type, &secret);
        let connect_res = imap::connect_and_login(
            &acc.imap_host,
            acc.imap_port,
            acc.imap_tls,
            acc.proxy_mode,
            acc.proxy_url.as_deref(),
            &acc.provider_id,
            &acc.email,
            &auth,
        )
        .await;

        let Ok(session) = connect_res else {
            tracing::debug!("IMAP IDLE connect failed for {}; retrying in {}s", acc.email, backoff_secs);
            tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
            backoff_secs = (backoff_secs * 2).min(60);
            continue;
        };

        backoff_secs = 10;
        // Refresh IDLE every 10 minutes so proxies/NAT routers don't silently drop it
        match imap::wait_inbox_idle(session, Duration::from_secs(600)).await {
            Ok(true) => {
                tracing::info!("IMAP IDLE received NewData for {}; triggering instant sync", acc.email);
                state.trigger_sync.notify_waiters();
            }
            Ok(false) => {
                // Normal timeout/interrupt; loop to refresh the IDLE connection
            }
            Err(e) => {
                tracing::debug!("IMAP IDLE error for {}: {e}; reconnecting", acc.email);
                tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                backoff_secs = (backoff_secs * 2).min(60);
            }
        }
    }
}

async fn sync_all_enabled_accounts(state: &Arc<DaemonState>) {
    let accounts: Vec<(AccountSummary, String)> = {
        let conn = state.db.lock().unwrap();
        db::list_accounts(&conn)
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a.enabled)
            .filter_map(|a| db::get_account(&conn, &a.id).ok().flatten())
            .collect()
    };

    if accounts.is_empty() {
        emit_sync_progress(
            state,
            "all",
            None,
            "done",
            0,
            0,
            Some("暂无启用的邮箱账号，请先添加或启用账号".to_string()),
        );
        return;
    }

    let mut total_new = 0usize;
    let mut errors = Vec::new();
    for (acc, secret_ref) in accounts {
        match sync_single_account(state, &acc, &secret_ref).await {
            Ok(n) => total_new += n,
            Err(e) => {
                let reason = format!("{}: {}", acc.email, e);
                emit_sync_progress(
                    state,
                    &acc.id,
                    None,
                    "error",
                    0,
                    0,
                    Some(reason.clone()),
                );
                errors.push(reason);
            }
        }
    }

    if errors.is_empty() {
        let msg = if total_new > 0 {
            format!("同步完成：拉取到 {total_new} 封新邮件")
        } else {
            "同步完成：所有邮箱已是最新".to_string()
        };
        emit_sync_progress(state, "all", None, "done", total_new, total_new, Some(msg));
    }

    state.shrink_db();
    let _ = trim_working_set();
}

/// Sync a single account by ID (discovers added/removed remote folders, syncs INBOX & Sent, reconciles).
pub async fn sync_account_by_id(state: &Arc<DaemonState>, account_id: &str) -> Result<usize> {
    let maybe_acc = {
        let conn = state.db.lock().unwrap();
        db::get_account(&conn, account_id)?
    };
    let Some((acc, secret_ref)) = maybe_acc else {
        return Err(CoreError::NotFound("账号不存在".into()));
    };
    if !acc.enabled || acc.provider_id == "demo" {
        emit_sync_progress(
            state,
            &acc.id,
            None,
            "done",
            0,
            0,
            Some(format!("{} 已是最新", acc.display_name.if_empty_or(&acc.email))),
        );
        return Ok(0);
    }

    match sync_single_account(state, &acc, &secret_ref).await {
        Ok(n) => {
            let label = if acc.display_name.trim().is_empty() {
                acc.email.as_str()
            } else {
                acc.display_name.as_str()
            };
            let msg = if n > 0 {
                format!("「{label}」同步完成：拉取到 {n} 封新邮件")
            } else {
                format!("「{label}」同步完成：文件夹与邮件已是最新")
            };
            emit_sync_progress(state, &acc.id, None, "done", n, n, Some(msg));
            state.shrink_db();
            let _ = trim_working_set();
            Ok(n)
        }
        Err(e) => {
            let reason = format!("{}: {}", acc.email, e);
            emit_sync_progress(state, &acc.id, None, "error", 0, 0, Some(reason));
            Err(e)
        }
    }
}

trait StrFallback {
    fn if_empty_or<'a>(&'a self, fallback: &'a str) -> &'a str;
}

impl StrFallback for String {
    fn if_empty_or<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.trim().is_empty() {
            fallback
        } else {
            self.as_str()
        }
    }
}

pub(crate) async fn resolve_secret_or_refresh(
    state: &Arc<DaemonState>,
    acc: &AccountSummary,
    secret_ref: &str,
) -> Result<String> {
    let raw = state
        .creds
        .get_secret(secret_ref)?
        .ok_or_else(|| CoreError::Auth("未找到账号凭据，请重新登录".into()))?;

    match acc.auth_type {
        AuthType::Password => Ok(raw),
        AuthType::Oauth2 => {
            let mut v: serde_json::Value = serde_json::from_str(&raw)
                .map_err(|_| CoreError::Auth("OAuth 凭据格式损坏".into()))?;
            let expires_at = v["tokens"]["expires_at"].as_i64().unwrap_or(0);
            let now = db::now_unix();
            // Silently refresh 5 minutes before expiration
            if expires_at > now + 300 {
                if let Some(tok) = v["tokens"]["access_token"].as_str() {
                    return Ok(tok.to_string());
                }
            }
            let refresh_tok = v["tokens"]["refresh_token"]
                .as_str()
                .ok_or_else(|| CoreError::Auth("缺少 OAuth refresh_token，请重新授权".into()))?
                .to_string();
            let client_id = v["client_id"].as_str().unwrap_or("").to_string();
            let client_secret = v["client_secret"].as_str().map(str::to_string);
            let reg = ProviderRegistry::load_with_override(&state.paths.data_dir);
            let token_url = reg
                .by_id(&acc.provider_id)
                .and_then(|p| p.oauth.as_ref())
                .map(|o| o.token_url.clone())
                .ok_or_else(|| CoreError::Auth("缺少 OAuth token_url".into()))?;

            let refreshed = oauth::refresh_access_token(
                &token_url,
                &client_id,
                client_secret.as_deref(),
                &refresh_tok,
                acc.proxy_mode,
                acc.proxy_url.as_deref(),
            )
            .await?;

            let access = refreshed.access_token.clone();
            v["tokens"] = serde_json::to_value(&refreshed)?;
            let _ = state.creds.set_secret(secret_ref, &v.to_string());
            Ok(access)
        }
    }
}

async fn sync_single_account(
    state: &Arc<DaemonState>,
    acc: &AccountSummary,
    secret_ref: &str,
) -> Result<usize> {
    emit_sync_progress(state, &acc.id, None, "connecting", 0, 0, None);
    let secret = resolve_secret_or_refresh(state, acc, secret_ref).await?;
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
    .await?;

    state.active_idle_count.fetch_add(1, Ordering::Relaxed);
    // Replay any queued offline remote operations FIRST so local offline changes win before reconciling
    replay_pending_remote_ops(state, &acc, &mut session).await;

    let folders = imap::discover_folders(&mut session).await?;
    let mut inbox_id = None;
    let mut inbox_remote = "INBOX".to_string();
    let mut sent_folder: Option<(String, String)> = None;
    let mut extra_reconcile_folders: Vec<(String, String, bool)> = Vec::new();
    let mut folders_changed = false;

    {
        let conn = state.db.lock().unwrap();
        let existing_remote_names: std::collections::HashSet<String> = conn
            .prepare("SELECT remote_name FROM folders WHERE account_id = ?1")
            .ok()
            .and_then(|mut stmt| {
                stmt.query_map(params![acc.id], |r| r.get::<_, String>(0))
                    .ok()
                    .map(|iter| iter.filter_map(|x| x.ok()).collect())
            })
            .unwrap_or_default();

        let discovered_remote_names: std::collections::HashSet<&str> =
            folders.iter().map(|f| f.remote_name.as_str()).collect();

        for f in &folders {
            if !existing_remote_names.contains(&f.remote_name) {
                folders_changed = true;
            }
            let fid = db::ensure_folder(
                &conn,
                &acc.id,
                &f.remote_name,
                &f.display_name,
                f.role.as_deref(),
            )?;
            if f.role.as_deref() == Some("inbox") {
                inbox_id = Some(fid);
                inbox_remote = f.remote_name.clone();
            } else if f.role.as_deref() == Some("sent") && sent_folder.is_none() {
                sent_folder = Some((fid, f.remote_name.clone()));
            } else if matches!(f.role.as_deref(), Some("trash") | Some("drafts") | Some("junk")) {
                let force_read = f.role.as_deref() == Some("drafts");
                extra_reconcile_folders.push((fid, f.remote_name.clone(), force_read));
            }
        }

        // Remove locally cached custom folders that no longer exist on the remote IMAP server
        if !folders.is_empty() {
            let stale_custom_ids: Vec<String> = conn
                .prepare("SELECT id, remote_name FROM folders WHERE account_id = ?1 AND role IS NULL")
                .ok()
                .and_then(|mut stmt| {
                    stmt.query_map(params![acc.id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .ok()
                    .map(|iter| {
                        iter.filter_map(|x| x.ok())
                            .filter(|(_, rname)| !discovered_remote_names.contains(rname.as_str()))
                            .map(|(id, _)| id)
                            .collect()
                    })
                })
                .unwrap_or_default();

            for stale_id in stale_custom_ids {
                if conn
                    .execute("DELETE FROM folders WHERE id = ?1", params![stale_id])
                    .is_ok()
                {
                    folders_changed = true;
                }
            }
        }
    }

    if folders_changed {
        state.notify_db_changed(&["folders"], Some(acc.id.clone()));
    }

    let mut synced_count = 0usize;
    if let Some(fid) = inbox_id {
        let last_uid: u32 = {
            let conn = state.db.lock().unwrap();
            conn.query_row(
                "SELECT COALESCE(last_synced_uid, 0) FROM folders WHERE id = ?1",
                params![fid],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as u32
        };

        emit_sync_progress(state, &acc.id, Some(&fid), "headers", 0, 0, None);
        let fetched = imap::fetch_new_messages(&mut session, &inbox_remote, last_uid, 50).await?;
        let total = fetched.len();
        synced_count = total;
        let mut max_uid = last_uid;

        let auto_copy_otp = state.config.lock().unwrap().auto_copy_otp;
        let now = db::now_unix();

        for (idx, raw_msg) in fetched.into_iter().enumerate() {
            if raw_msg.uid > max_uid {
                max_uid = raw_msg.uid;
            }
            let parsed = mime::parse_raw_message(&raw_msg.raw_bytes, raw_msg.internal_date_unix);
            let age_secs = (now - parsed.sent_at).max(0);
            let otp_code = if age_secs <= state.otp.max_age_secs() {
                state
                    .otp
                    .extract(&parsed.from_addr, &parsed.subject, &parsed.text_plain)
            } else {
                None
            };
            let raw_blob = state.blobs.put_bytes(&raw_msg.raw_bytes, "eml").ok();

            let msg_id = {
                let conn = state.db.lock().unwrap();
                db::insert_parsed_message(
                    &conn,
                    &state.blobs,
                    &acc.id,
                    &fid,
                    raw_msg.uid,
                    raw_msg.is_read,
                    raw_msg.is_starred,
                    &parsed,
                    true,
                    raw_blob.as_deref(),
                    otp_code.as_deref(),
                )?
            };

            if !raw_msg.is_read && last_uid > 0 {
                if let Some(code) = &otp_code {
                    let auto_copied = if auto_copy_otp {
                        set_clipboard_text(code).is_ok()
                    } else {
                        false
                    };
                    let _ = state.event_tx.send(RpcPacket::event(
                        events::OTP_DETECTED,
                        json!(OtpDetectedEvent {
                            message_id: msg_id.clone(),
                            code: code.clone(),
                            sender_name: if parsed.from_name.is_empty() {
                                parsed.from_addr.clone()
                            } else {
                                parsed.from_name.clone()
                            },
                            subject: parsed.subject.clone(),
                            auto_copied,
                        }),
                    ));
                }

                // Trigger custom themed Win32 notification card (falls back to Windows Toast)
                if let Some(notifier) = state.notifier.lock().unwrap().clone() {
                    let sender = if parsed.from_name.is_empty() {
                        parsed.from_addr.clone()
                    } else {
                        parsed.from_name.clone()
                    };
                    let cfg_theme = {
                        let cfg = state.config.lock().unwrap();
                        NotificationTheme {
                            theme: cfg.theme.clone(),
                            glass_style: cfg.glass_style.clone(),
                            glass_intensity: cfg.glass_intensity,
                        }
                    };
                    let _ = notifier.show(&MailNotification {
                        message_id: msg_id.clone(),
                        original_folder_id: Some(fid.clone()),
                        sender,
                        subject: parsed.subject.clone(),
                        body_preview: parsed.snippet.clone(),
                        otp_code: otp_code.clone(),
                        theme: cfg_theme,
                        is_test: false,
                    });
                }

                let _ = state.event_tx.send(RpcPacket::event(
                    events::NEW_MAIL,
                    json!(NewMailEvent {
                        account_id: acc.id.clone(),
                        folder_id: fid.clone(),
                        message_id: msg_id,
                        subject: parsed.subject,
                        from_name: parsed.from_name,
                        from_addr: parsed.from_addr,
                        otp_code,
                    }),
                ));
            }

            emit_sync_progress(state, &acc.id, Some(&fid), "bodies", idx + 1, total, None);
        }

        if max_uid > last_uid {
            let conn = state.db.lock().unwrap();
            let _ = conn.execute(
                "UPDATE folders SET last_synced_uid = ?1 WHERE id = ?2",
                params![max_uid as i64, fid],
            );
        }
        let (reconciled_del, reconciled_upd) =
            reconcile_local_folder(state, &mut session, &fid, &inbox_remote, false).await;
        if synced_count > 0 || reconciled_del > 0 || reconciled_upd > 0 {
            state.notify_db_changed(&["messages", "folders"], Some(acc.id.clone()));
        }
    }

    // Also sync remote Sent folder so 「已发送」 stays up to date (never triggers unread/toast)
    if let Some((sfid, sremote)) = sent_folder {
        let sent_last_uid: u32 = {
            let conn = state.db.lock().unwrap();
            conn.query_row(
                "SELECT COALESCE(last_synced_uid, 0) FROM folders WHERE id = ?1",
                params![sfid],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as u32
        };

        if let Ok(sent_fetched) = imap::fetch_new_messages(&mut session, &sremote, sent_last_uid, 50).await {
            let mut sent_max_uid = sent_last_uid;
            let mut sent_added = 0usize;
            for raw_msg in sent_fetched {
                if raw_msg.uid > sent_max_uid {
                    sent_max_uid = raw_msg.uid;
                }
                let parsed = mime::parse_raw_message(&raw_msg.raw_bytes, raw_msg.internal_date_unix);
                let raw_blob = state.blobs.put_bytes(&raw_msg.raw_bytes, "eml").ok();
                let conn = state.db.lock().unwrap();
                // Replace any temporary local sent copy matching the same Message-ID
                if let Some(mid) = parsed.message_id_hdr.as_deref() {
                    if !mid.is_empty() {
                        let _ = conn.execute(
                            "DELETE FROM messages WHERE account_id = ?1 AND folder_id IN (SELECT id FROM folders WHERE account_id = ?1 AND role = 'sent') AND remote_uid >= 2000000000 AND message_id_hdr = ?2",
                            params![acc.id, mid],
                        );
                    }
                }
                if db::insert_parsed_message(
                    &conn,
                    &state.blobs,
                    &acc.id,
                    &sfid,
                    raw_msg.uid,
                    true,
                    raw_msg.is_starred,
                    &parsed,
                    true,
                    raw_blob.as_deref(),
                    None,
                )
                .is_ok()
                {
                    sent_added += 1;
                }
            }
            if sent_max_uid > sent_last_uid {
                let conn = state.db.lock().unwrap();
                let _ = conn.execute(
                    "UPDATE folders SET last_synced_uid = ?1 WHERE id = ?2",
                    params![sent_max_uid as i64, sfid],
                );
            }
            let (s_del, s_upd) =
                reconcile_local_folder(state, &mut session, &sfid, &sremote, true).await;
            if sent_added > 0 || s_del > 0 || s_upd > 0 {
                state.notify_db_changed(&["messages", "folders"], Some(acc.id.clone()));
            }
        }
    }

    // Reconcile Trash / Drafts / Junk folders so remote deletions and flag changes stay aligned automatically
    for (efid, eremote, force_read) in extra_reconcile_folders {
        let (e_del, e_upd) =
            reconcile_local_folder(state, &mut session, &efid, &eremote, force_read).await;
        if e_del > 0 || e_upd > 0 {
            state.notify_db_changed(&["messages", "folders"], Some(acc.id.clone()));
        }
    }

    let _ = session.logout().await;
    state.active_idle_count.fetch_sub(1, Ordering::Relaxed);
    emit_sync_progress(state, &acc.id, None, "idle", synced_count, synced_count, None);
    Ok(synced_count)
}

/// Replay persisted offline remote operations (`\Seen`, `\Flagged`, move-to-trash, permanent delete, draft delete).
async fn replay_pending_remote_ops(
    state: &Arc<DaemonState>,
    acc: &AccountSummary,
    session: &mut imap::TlsImapSession,
) {
    let ops = {
        let conn = state.db.lock().unwrap();
        db::list_pending_remote_ops(&conn, &acc.id).unwrap_or_default()
    };
    if ops.is_empty() {
        return;
    }

    for op in ops {
        let res = match op.op_type.as_str() {
            "flag_seen" => {
                imap::update_remote_flags_batch(session, &op.folder_name, &op.uids, "\\Seen", op.bool_val)
                    .await
            }
            "flag_starred" => {
                imap::update_remote_flags_batch(session, &op.folder_name, &op.uids, "\\Flagged", op.bool_val)
                    .await
            }
            "move_trash" => {
                if let Some(dst) = op.target_folder.as_deref() {
                    imap::move_remote_messages_batch(session, &op.folder_name, dst, &op.uids).await
                } else {
                    Ok(())
                }
            }
            "delete_perm" | "delete_draft" => {
                let mut err = Ok(());
                for uid in &op.uids {
                    if let Err(e) = imap::delete_remote_message(session, &op.folder_name, *uid).await {
                        err = Err(e);
                        break;
                    }
                }
                err
            }
            _ => Ok(()),
        };

        let conn = state.db.lock().unwrap();
        match res {
            Ok(()) => {
                let _ = db::delete_pending_remote_op(&conn, op.id);
                tracing::info!("Replayed offline remote op id={} type={} ({})", op.id, op.op_type, acc.email);
            }
            Err(e) => {
                if op.attempts >= 8 {
                    tracing::warn!(
                        "Dropping offline remote op id={} type={} after {} attempts: {e}",
                        op.id,
                        op.op_type,
                        op.attempts
                    );
                    let _ = db::delete_pending_remote_op(&conn, op.id);
                } else {
                    tracing::warn!("Retry pending offline op id={} type={} failed: {e}", op.id, op.op_type);
                    let _ = db::bump_pending_remote_op_attempt(&conn, op.id);
                }
            }
        }
    }
}

/// Reconcile a single local folder against the remote IMAP server:
/// 1. Delete locally cached messages whose real UID no longer exists remotely (remote delete/move -> local delete).
/// 2. Sync remote `\Seen` and `\Flagged` changes back into local SQLite.
/// Includes a safety guard against UIDVALIDITY resets (zero overlap when both sides are non-empty).
async fn reconcile_local_folder(
    state: &Arc<DaemonState>,
    session: &mut imap::TlsImapSession,
    folder_id: &str,
    remote_name: &str,
    force_read: bool,
) -> (usize, usize) {
    let local_rows: Vec<(String, u32, bool, bool)> = {
        let conn = state.db.lock().unwrap();
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, remote_uid, is_read, is_starred
             FROM messages
             WHERE folder_id = ?1 AND remote_uid > 0 AND remote_uid < 2000000000",
        ) else {
            return (0, 0);
        };
        let rows = stmt
            .query_map(params![folder_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? as u32,
                    r.get::<_, i64>(2)? != 0,
                    r.get::<_, i64>(3)? != 0,
                ))
            })
            .ok()
            .map(|iter| iter.filter_map(|x| x.ok()).collect())
            .unwrap_or_default();
        rows
    };

    if local_rows.is_empty() {
        return (0, 0);
    }

    let local_uids: Vec<u32> = local_rows.iter().map(|r| r.1).collect();
    let snapshot = match imap::fetch_folder_reconcile_snapshot(session, remote_name, &local_uids).await
    {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("Folder reconcile skipped for {remote_name}: {e}");
            return (0, 0);
        }
    };

    // Safety guard: if remote folder is non-empty and shares zero UIDs with >= 5 local emails,
    // UIDVALIDITY likely changed (folder rebuilt server-side). Skip blind deletion to avoid data loss.
    let overlap_count = local_rows
        .iter()
        .filter(|r| snapshot.existing_uids.contains(&r.1))
        .count();
    if !snapshot.existing_uids.is_empty() && local_rows.len() >= 5 && overlap_count == 0 {
        tracing::warn!(
            "Skipping remote deletion reconcile for {remote_name}: 0 UID overlap (possible UIDVALIDITY change: {:?})",
            snapshot.uid_validity
        );
        return (0, 0);
    }

    let flag_map: std::collections::HashMap<u32, (bool, bool)> = snapshot
        .flags
        .into_iter()
        .map(|f| (f.uid, (f.is_read, f.is_starred)))
        .collect();

    let mut deleted = 0usize;
    let mut updated = 0usize;
    let conn = state.db.lock().unwrap();
    for (id, uid, local_read, local_starred) in local_rows {
        if !snapshot.existing_uids.contains(&uid) {
            if conn
                .execute("DELETE FROM messages WHERE id = ?1", params![id])
                .is_ok()
            {
                deleted += 1;
            }
        } else if let Some(&(remote_read, remote_starred)) = flag_map.get(&uid) {
            let desired_read = if force_read { true } else { remote_read };
            if desired_read != local_read || remote_starred != local_starred {
                if conn
                    .execute(
                        "UPDATE messages SET is_read = ?1, is_starred = ?2 WHERE id = ?3",
                        params![
                            if desired_read { 1 } else { 0 },
                            if remote_starred { 1 } else { 0 },
                            id
                        ],
                    )
                    .is_ok()
                {
                    updated += 1;
                }
            }
        }
    }

    if deleted > 0 || updated > 0 {
        tracing::info!(
            "Reconciled folder {remote_name}: deleted={deleted}, flags_updated={updated}"
        );
    }
    (deleted, updated)
}

/// On-demand sync for any single remote IMAP folder (e.g. Drafts, Spam, Trash, Starred, All Mail, custom labels).
pub async fn sync_single_folder(state: &Arc<DaemonState>, folder_id: &str) -> Result<usize> {
    let (acc_id, remote_name, display_name, role, last_uid) = {
        let conn = state.db.lock().unwrap();
        conn.query_row(
            "SELECT account_id, remote_name, display_name, role, COALESCE(last_synced_uid, 0)
             FROM folders WHERE id = ?1",
            params![folder_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)? as u32,
                ))
            },
        )?
    };

    let (acc, secret_ref) = {
        let conn = state.db.lock().unwrap();
        db::get_account(&conn, &acc_id)?
            .ok_or_else(|| CoreError::NotFound("账号不存在".into()))?
    };

    if !acc.enabled || acc.provider_id == "demo" {
        return Ok(0);
    }

    emit_sync_progress(state, &acc.id, Some(folder_id), "connecting", 0, 0, None);
    let secret = resolve_secret_or_refresh(state, &acc, &secret_ref).await?;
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
    .await?;

    emit_sync_progress(state, &acc.id, Some(folder_id), "headers", 0, 0, None);
    let fetched = match imap::fetch_new_messages(&mut session, &remote_name, last_uid, 50).await {
        Ok(list) => list,
        Err(e) => {
            let _ = session.logout().await;
            emit_sync_progress(state, &acc.id, Some(folder_id), "idle", 0, 0, None);
            return Err(e);
        }
    };

    let total = fetched.len();
    let mut max_uid = last_uid;
    let force_read = matches!(role.as_deref(), Some("sent") | Some("drafts"));
    let is_sent = role.as_deref() == Some("sent");

    for (idx, raw_msg) in fetched.into_iter().enumerate() {
        if raw_msg.uid > max_uid {
            max_uid = raw_msg.uid;
        }
        let parsed = mime::parse_raw_message(&raw_msg.raw_bytes, raw_msg.internal_date_unix);
        let raw_blob = state.blobs.put_bytes(&raw_msg.raw_bytes, "eml").ok();
        let conn = state.db.lock().unwrap();
        if is_sent {
            if let Some(mid) = parsed.message_id_hdr.as_deref() {
                if !mid.is_empty() {
                    let _ = conn.execute(
                        "DELETE FROM messages WHERE account_id = ?1 AND folder_id IN (SELECT id FROM folders WHERE account_id = ?1 AND role = 'sent') AND remote_uid >= 2000000000 AND message_id_hdr = ?2",
                        params![acc.id, mid],
                    );
                }
            }
        }
        let _ = db::insert_parsed_message(
            &conn,
            &state.blobs,
            &acc.id,
            folder_id,
            raw_msg.uid,
            if force_read { true } else { raw_msg.is_read },
            raw_msg.is_starred,
            &parsed,
            true,
            raw_blob.as_deref(),
            None,
        );
        drop(conn);
        emit_sync_progress(state, &acc.id, Some(folder_id), "bodies", idx + 1, total, None);
    }

    if max_uid > last_uid {
        let conn = state.db.lock().unwrap();
        let _ = conn.execute(
            "UPDATE folders SET last_synced_uid = ?1 WHERE id = ?2",
            params![max_uid as i64, folder_id],
        );
    }
    let (reconciled_del, reconciled_upd) =
        reconcile_local_folder(state, &mut session, folder_id, &remote_name, force_read).await;
    let _ = session.logout().await;

    if total > 0 || reconciled_del > 0 || reconciled_upd > 0 {
        state.notify_db_changed(&["messages", "folders"], Some(acc.id.clone()));
    }
    let done_msg = if total > 0 {
        format!("已同步「{display_name}」：{total} 封邮件")
    } else {
        format!("「{display_name}」已是最新")
    };
    emit_sync_progress(state, &acc.id, Some(folder_id), "done", total, total, Some(done_msg));
    Ok(total)
}

/// On-demand body fetch for older header-only messages.
pub async fn fetch_message_body_on_demand(
    state: &Arc<DaemonState>,
    message_id: &str,
) -> Result<bool> {
    let (acc_id, folder_remote, uid, is_read, is_starred) = {
        let conn = state.db.lock().unwrap();
        conn.query_row(
            "SELECT m.account_id, f.remote_name, m.remote_uid, m.is_read, m.is_starred
             FROM messages m JOIN folders f ON m.folder_id = f.id
             WHERE m.id = ?1",
            params![message_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? as u32,
                    r.get::<_, i64>(3)? != 0,
                    r.get::<_, i64>(4)? != 0,
                ))
            },
        )?
    };
    let _ = (is_read, is_starred);

    let (acc, secret_ref) = {
        let conn = state.db.lock().unwrap();
        db::get_account(&conn, &acc_id)?
            .ok_or_else(|| CoreError::NotFound("账号不存在".into()))?
    };
    let secret = resolve_secret_or_refresh(state, &acc, &secret_ref).await?;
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
    .await?;

    let raw_bytes = imap::fetch_single_raw(&mut session, &folder_remote, uid).await?;
    let _ = session.logout().await;

    let parsed = mime::parse_raw_message(&raw_bytes, db::now_unix());
    let raw_blob = state.blobs.put_bytes(&raw_bytes, "eml").ok();
    let html_source = parsed
        .html_raw
        .unwrap_or_else(|| seeyoumail_core::sanitize::plain_text_to_html(&parsed.text_plain));
    let sanitized = seeyoumail_core::sanitize::sanitize_email_html(&html_source, true);
    let stored_html = state.blobs.store_html_or_inline(&sanitized.html)?;

    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO message_bodies (message_id, text_plain, html_sanitized, raw_eml_blob, has_remote_imgs)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                message_id,
                parsed.text_plain,
                stored_html,
                raw_blob,
                if sanitized.has_remote_imgs { 1 } else { 0 }
            ],
        )?;
        conn.execute(
            "UPDATE messages SET body_synced = 1 WHERE id = ?1",
            params![message_id],
        )?;
    }

    state.notify_db_changed(&["messages"], Some(acc_id));
    state.shrink_db();
    Ok(true)
}

/// On-demand attachment download to local blob cache (or user-specified save path).
pub async fn download_attachment_on_demand(
    state: &Arc<DaemonState>,
    attachment_id: &str,
    save_to: Option<&str>,
) -> Result<String> {
    let (msg_id, filename, existing_blob) = {
        let conn = state.db.lock().unwrap();
        conn.query_row(
            "SELECT message_id, filename, local_blob_path FROM attachments WHERE id = ?1",
            params![attachment_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)),
        )?
    };

    let blob_path = if let Some(rel) = existing_blob {
        state.blobs.resolve(&rel)
    } else {
        let raw_blob: Option<String> = {
            let conn = state.db.lock().unwrap();
            conn.query_row(
                "SELECT raw_eml_blob FROM message_bodies WHERE message_id = ?1",
                params![msg_id],
                |r| r.get(0),
            )
            .ok()
            .flatten()
        };
        let raw_bytes = if let Some(rel) = raw_blob {
            state.blobs.read_bytes(&rel)?
        } else {
            return Err(CoreError::NotFound("原始邮件尚未缓存，请先打开邮件正文".into()));
        };
        let parser = mail_parser::MessageParser::default();
        let parsed = parser
            .parse(&raw_bytes)
            .ok_or_else(|| CoreError::Protocol("MIME 解析失败".into()))?;
        let mut found_bytes = None;
        for part in parsed.attachments() {
            if mail_parser::MimeHeaders::attachment_name(part) == Some(filename.as_str()) {
                found_bytes = Some(part.contents().to_vec());
                break;
            }
        }
        let bytes = found_bytes.ok_or_else(|| CoreError::NotFound("附件内容不存在".into()))?;
        let ext = std::path::Path::new(&filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("bin");
        let rel = state.blobs.put_bytes(&bytes, ext)?;
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "UPDATE attachments SET local_blob_path = ?1 WHERE id = ?2",
                params![rel, attachment_id],
            )?;
        }
        state.blobs.resolve(&rel)
    };

    if let Some(dest) = save_to {
        std::fs::copy(&blob_path, dest)?;
        Ok(dest.to_string())
    } else {
        Ok(blob_path.to_string_lossy().to_string())
    }
}

/// Process all due outbox items whose 5-second undo window has elapsed.
async fn process_due_outbox(state: &Arc<DaemonState>) {
    let due = {
        let conn = state.db.lock().unwrap();
        db::list_outbox_due(&conn, db::now_unix()).unwrap_or_default()
    };

    for item in due {
        // Mark as sending
        {
            let conn = state.db.lock().unwrap();
            let _ = conn.execute(
                "UPDATE outbox_queue SET status = 'sending' WHERE id = ?1 AND status IN ('pending_undo','queued','retry_wait')",
                params![item.id],
            );
        }
        emit_outbox_status(state, &item.id, &item.account_id, "sending", item.retry_count, None);

        let send_res = async {
            let (acc, secret_ref) = {
                let conn = state.db.lock().unwrap();
                db::get_account(&conn, &item.account_id)?
                    .ok_or_else(|| CoreError::NotFound("发信账号不存在".into()))?
            };
            let secret = resolve_secret_or_refresh(state, &acc, &secret_ref).await?;
            let auth = match acc.auth_type {
                AuthType::Password => smtp::SmtpAuth::Password(secret.clone()),
                AuthType::Oauth2 => smtp::SmtpAuth::OAuth2 {
                    access_token: secret.clone(),
                },
            };
            let rcpts: Vec<String> = serde_json::from_str(&item.recipients_json)?;
            let raw = state.blobs.read_bytes(&item.raw_rfc5322_blob)?;
            smtp::send_raw_smtp(&acc, &auth, &rcpts, &raw).await?;

            // Resolve the account's Sent folder (prefer discovered remote folder over placeholder "Sent")
            let (sent_fid, sent_remote_name) = {
                let conn = state.db.lock().unwrap();
                let existing: Option<(String, String)> = conn
                    .query_row(
                        "SELECT id, remote_name FROM folders
                         WHERE account_id = ?1 AND role = 'sent'
                         ORDER BY CASE WHEN remote_name != 'Sent' THEN 0 ELSE 1 END, last_synced_uid DESC
                         LIMIT 1",
                        params![acc.id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .ok();
                if let Some(pair) = existing {
                    pair
                } else {
                    let fid = db::ensure_folder(&conn, &acc.id, "Sent", "已发送", Some("sent"))?;
                    (fid, "Sent".to_string())
                }
            };

            // Insert a local copy immediately so 「已发送」 displays it without waiting for IMAP sync
            {
                let parsed = mime::parse_raw_message(&raw, db::now_unix());
                let conn = state.db.lock().unwrap();
                let next_local_uid: u32 = conn
                    .query_row(
                        "SELECT COALESCE(MAX(remote_uid), 2000000000) FROM messages WHERE folder_id = ?1 AND remote_uid >= 2000000000",
                        params![sent_fid],
                        |r| r.get::<_, i64>(0),
                    )
                    .map(|v| (v.max(2_000_000_000) + 1) as u32)
                    .unwrap_or(2_000_000_001);
                let _ = db::insert_parsed_message(
                    &conn,
                    &state.blobs,
                    &acc.id,
                    &sent_fid,
                    next_local_uid,
                    true,
                    false,
                    &parsed,
                    true,
                    Some(&item.raw_rfc5322_blob),
                    None,
                );
            }

            // Append to remote Sent folder unless provider auto-archives (Gmail/Outlook/QQ)
            let reg = ProviderRegistry::load_with_override(&state.paths.data_dir);
            if !reg.server_auto_saves_sent(&acc.provider_id, &acc.smtp_host) {
                let imap_auth = imap::auth_from_secret(acc.auth_type, &secret);
                if let Ok(mut session) = imap::connect_and_login(
                    &acc.imap_host,
                    acc.imap_port,
                    acc.imap_tls,
                    acc.proxy_mode,
                    acc.proxy_url.as_deref(),
                    &acc.provider_id,
                    &acc.email,
                    &imap_auth,
                )
                .await
                {
                    let _ = imap::append_sent_message(&mut session, &sent_remote_name, &raw).await;
                    let _ = session.logout().await;
                }
            }
            Ok::<(), CoreError>(())
        }
        .await;

        match send_res {
            Ok(()) => {
                let conn = state.db.lock().unwrap();
                let _ = conn.execute(
                    "UPDATE outbox_queue SET status = 'sent', last_error = NULL WHERE id = ?1",
                    params![item.id],
                );
                if let Some(did) = &item.draft_id {
                    let _ = conn.execute("DELETE FROM drafts WHERE id = ?1", params![did]);
                }
                drop(conn);
                emit_outbox_status(state, &item.id, &item.account_id, "sent", item.retry_count, None);
                state.notify_db_changed(&["outbox_queue", "drafts", "messages", "folders"], Some(item.account_id));
            }
            Err(e) => {
                let err_str = e.to_string();
                let is_permanent = err_str.contains("PERMANENT(");
                if is_permanent || item.retry_count as usize >= RETRY_BACKOFF_SECS.len() {
                    let conn = state.db.lock().unwrap();
                    let _ = conn.execute(
                        "UPDATE outbox_queue SET status = 'failed', last_error = ?1 WHERE id = ?2",
                        params![err_str, item.id],
                    );
                    drop(conn);
                    emit_outbox_status(
                        state,
                        &item.id,
                        &item.account_id,
                        "failed",
                        item.retry_count,
                        Some(err_str),
                    );
                } else {
                    let next_retry = item.retry_count + 1;
                    let delay = RETRY_BACKOFF_SECS
                        .get(item.retry_count as usize)
                        .copied()
                        .unwrap_or(900);
                    let send_after = db::now_unix() + delay;
                    let conn = state.db.lock().unwrap();
                    let _ = conn.execute(
                        "UPDATE outbox_queue SET status = 'retry_wait', retry_count = ?1, send_after_at = ?2, last_error = ?3 WHERE id = ?4",
                        params![next_retry, send_after, err_str, item.id],
                    );
                    drop(conn);
                    emit_outbox_status(
                        state,
                        &item.id,
                        &item.account_id,
                        "retry_wait",
                        next_retry,
                        Some(err_str),
                    );
                }
                state.notify_db_changed(&["outbox_queue"], Some(item.account_id));
            }
        }
    }
}

fn emit_sync_progress(
    state: &Arc<DaemonState>,
    account_id: &str,
    folder_id: Option<&str>,
    phase: &str,
    synced: usize,
    total: usize,
    message: Option<String>,
) {
    let _ = state.event_tx.send(RpcPacket::event(
        events::SYNC_PROGRESS,
        json!(SyncProgressEvent {
            account_id: account_id.to_string(),
            folder_id: folder_id.map(str::to_string),
            phase: phase.to_string(),
            synced,
            total,
            message,
        }),
    ));
}

fn emit_outbox_status(
    state: &Arc<DaemonState>,
    outbox_id: &str,
    account_id: &str,
    status: &str,
    retry_count: i32,
    last_error: Option<String>,
) {
    let _ = state.event_tx.send(RpcPacket::event(
        events::OUTBOX_STATUS,
        json!(OutboxStatusEvent {
            outbox_id: outbox_id.to_string(),
            account_id: account_id.to_string(),
            status: status.to_string(),
            retry_count,
            last_error,
        }),
    ));
}
