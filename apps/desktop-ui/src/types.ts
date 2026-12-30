export type ProxyMode = 'direct' | 'system' | 'custom';
export type TlsMode = 'tls' | 'starttls';
export type AuthType = 'password' | 'oauth2';

export interface AppConfig {
  language: string;
  theme: 'system' | 'light' | 'dark';
  glass_style: 'white-flow' | 'aurora' | 'minimal';
  glass_intensity: number;
  close_grace_secs: number; // 0 | 30 | 120 | -1
  undo_send_secs: number; // 0 | 5 | 10
  auto_copy_otp: boolean;
  autostart: boolean;
  view_mode: 'threaded' | 'flat';
  density: 'comfortable' | 'compact';
  default_sync_days: number;
  check_updates: boolean;
  last_update_check_at: number;
  sidebar_width: number;
  list_width: number;
  update_repo: string;
  sync_delete_remote: boolean;
  sync_drafts_remote: boolean;
  sync_mode: 'poll_180' | 'poll_30' | 'idle_push';
}

export interface ProviderPreset {
  id: string;
  name: string;
  domains: string[];
  imap_host: string;
  imap_port: number;
  imap_tls: TlsMode;
  smtp_host: string;
  smtp_port: number;
  smtp_tls: TlsMode;
  default_auth: AuthType;
  supported_auth: AuthType[];
  requires_imap_id: boolean;
  server_auto_saves_sent: boolean;
  recommend_proxy: boolean;
  auth_hint: string;
  oauth?: {
    auth_url: string;
    token_url: string;
    scopes: string[];
    default_client_id: string;
  };
}

export interface BootstrapInfo {
  data_dir: string;
  portable: boolean;
  config: AppConfig;
  providers: ProviderPreset[];
  startup_args: {
    open_message_id: string | null;
    compose: boolean;
  };
}

export interface AccountSummary {
  id: string;
  email: string;
  display_name: string;
  provider_id: string;
  auth_type: AuthType;
  imap_host: string;
  imap_port: number;
  imap_tls: TlsMode;
  smtp_host: string;
  smtp_port: number;
  smtp_tls: TlsMode;
  proxy_mode: ProxyMode;
  proxy_url: string | null;
  sync_days: number;
  enabled: boolean;
  created_at: number;
}

export interface FolderRow {
  id: string;
  account_id: string;
  remote_name: string;
  display_name: string;
  role: string | null;
  unread_count: number;
  total_count: number;
}

export interface SidebarCounts {
  unified_unread: number;
  set_aside_count: number;
  starred_count: number;
  drafts_count: number;
  outbox_pending: number;
}

export interface MessageListItem {
  id: string;
  account_id: string;
  folder_id: string;
  thread_key: string;
  thread_count: number;
  subject: string;
  from_name: string;
  from_addr: string;
  to_display?: string;
  snippet: string;
  sent_at: number;
  received_at: number;
  is_read: boolean;
  is_starred: boolean;
  is_set_aside: boolean;
  set_aside_note: string | null;
  has_attachments: boolean;
  body_synced: boolean;
  otp_code: string | null;
}

export interface AttachmentDetail {
  id: string;
  message_id: string;
  part_id: string;
  filename: string;
  mime_type: string;
  content_id: string | null;
  size_bytes: number;
  is_inline: boolean;
  local_blob_path: string | null;
}

export interface MessageDetail extends MessageListItem {
  remote_uid: number;
  message_id_hdr: string | null;
  in_reply_to: string | null;
  references_hdr: string | null;
  to_json: string;
  cc_json: string;
  text_plain: string;
  html_sanitized: string;
  has_remote_imgs: boolean;
  sender_trusted: boolean;
  attachments: AttachmentDetail[];
}

export interface DraftRow {
  id: string;
  account_id: string;
  to_json: string;
  cc_json: string;
  bcc_json: string;
  subject: string;
  html_body: string;
  text_body: string;
  in_reply_to: string | null;
  references_hdr: string | null;
  attachments_json: string;
  updated_at: number;
}

export interface OutboxRow {
  id: string;
  account_id: string;
  idempotency_key: string;
  status: string;
  send_after_at: number;
  retry_count: number;
  last_error: string | null;
  created_at: number;
}

export interface DaemonStatus {
  pid: number;
  uptime_secs: number;
  working_set_bytes: number;
  private_bytes: number;
  accounts_total: number;
  active_idle_count: number;
  pending_outbox_count: number;
  data_dir: string;
  portable: boolean;
}

export interface DirectoryContact {
  id: string;
  account_id: string;
  email: string;
  display_name: string;
  group_path: string;
  title: string;
  phone: string;
  source: 'carddav' | 'domain_inferred' | string;
}

export interface AccountDirectory {
  account_id: string;
  account_email: string;
  account_display_name: string;
  domain: string;
  is_enterprise_domain: boolean;
  synced_count: number;
  inferred_count: number;
  contacts: DirectoryContact[];
}

export interface ContactsSyncResult {
  synced_accounts: number;
  total_contacts: number;
  message: string;
}
