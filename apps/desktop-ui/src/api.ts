import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type {
  AccountSummary,
  AppConfig,
  BootstrapInfo,
  DaemonStatus,
  DraftRow,
  FolderRow,
  MessageDetail,
  MessageListItem,
  OutboxRow,
  SidebarCounts,
} from './types';

export const isTauri = () => typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

const defaultConfig: AppConfig = {
  language: 'zh-CN',
  theme: 'system',
  glass_style: 'white-flow',
  glass_intensity: 65,
  close_grace_secs: 30,
  undo_send_secs: 5,
  auto_copy_otp: false,
  autostart: false,
  view_mode: 'threaded',
  density: 'comfortable',
  default_sync_days: 90,
  check_updates: true,
  last_update_check_at: 0,
  sidebar_width: 220,
  list_width: 340,
  update_repo: 'Obj4ct/SeeYouMail',
  sync_delete_remote: false,
  sync_drafts_remote: false,
  sync_mode: 'poll_30',
};

export async function getBootstrapInfo(): Promise<BootstrapInfo> {
  if (!isTauri()) {
    return {
      data_dir: 'preview://memory',
      portable: false,
      config: defaultConfig,
      providers: [],
      startup_args: { open_message_id: null, compose: false },
    };
  }
  return invoke<BootstrapInfo>('get_bootstrap_info');
}

export async function listAccounts(): Promise<AccountSummary[]> {
  if (!isTauri()) return [];
  return invoke<AccountSummary[]>('db_list_accounts');
}

export async function listFolders(accountId?: string): Promise<FolderRow[]> {
  if (!isTauri()) return [];
  return invoke<FolderRow[]>('db_list_folders', { accountId: accountId ?? null });
}

export async function getSidebarCounts(): Promise<SidebarCounts> {
  if (!isTauri()) {
    return {
      unified_unread: 0,
      set_aside_count: 0,
      starred_count: 0,
      drafts_count: 0,
      outbox_pending: 0,
    };
  }
  return invoke<SidebarCounts>('db_sidebar_counts');
}

export async function queryMessages(params: {
  scope: string;
  folderId?: string | null;
  accountId?: string | null;
  filter: string;
  threaded: boolean;
  limit?: number;
  offset?: number;
}): Promise<MessageListItem[]> {
  if (!isTauri()) return [];
  return invoke<MessageListItem[]>('db_query_messages', {
    scope: params.scope,
    folderId: params.folderId ?? null,
    accountId: params.accountId ?? null,
    filter: params.filter,
    threaded: params.threaded,
    limit: params.limit ?? 200,
    offset: params.offset ?? 0,
  });
}

export async function searchMessages(query: string, limit = 100): Promise<MessageListItem[]> {
  if (!isTauri()) return [];
  return invoke<MessageListItem[]>('db_search_messages', { query, limit });
}

export async function getMessageDetail(messageId: string): Promise<MessageDetail | null> {
  if (!isTauri()) return null;
  return invoke<MessageDetail | null>('db_get_message_detail', { messageId });
}

export async function getThreadMessages(threadKey: string): Promise<MessageDetail[]> {
  if (!isTauri()) return [];
  return invoke<MessageDetail[]>('db_get_thread_messages', { threadKey });
}

export async function listDrafts(): Promise<DraftRow[]> {
  if (!isTauri()) return [];
  return invoke<DraftRow[]>('db_list_drafts');
}

export async function listOutbox(): Promise<OutboxRow[]> {
  if (!isTauri()) return [];
  return invoke<OutboxRow[]>('db_list_outbox');
}

export async function daemonCall<T = unknown>(method: string, params?: unknown): Promise<T> {
  if (!isTauri()) {
    throw new Error('仅在桌面端运行模式下支持后台服务调用');
  }
  return invoke<T>('daemon_call', { method, params: params ?? null });
}

export async function getDaemonStatus(): Promise<DaemonStatus | null> {
  if (!isTauri()) return null;
  try {
    return await daemonCall<DaemonStatus>('daemon.status');
  } catch {
    return null;
  }
}

export async function copyText(text: string): Promise<void> {
  if (isTauri()) {
    await invoke('copy_text', { text });
  } else {
    await navigator.clipboard.writeText(text);
  }
}

export async function openExternalUrl(url: string): Promise<void> {
  if (isTauri()) {
    await invoke('open_external_url', { url });
  } else {
    window.open(url, '_blank', 'noopener,noreferrer');
  }
}

export async function openLocalFile(path: string): Promise<void> {
  if (isTauri()) {
    await invoke('open_local_file', { path });
  }
}

export interface PreviewFileData {
  base64: string;
  mime_type: string;
  size_bytes: number;
}

export async function readPreviewFile(path: string): Promise<PreviewFileData> {
  if (!isTauri()) {
    throw new Error('仅桌面客户端支持内嵌附件预览');
  }
  return invoke<PreviewFileData>('read_preview_file', { path });
}

export interface PickedFile {
  filename: string;
  path: string;
  size_bytes: number;
  mime_type: string;
}

export async function pickFiles(): Promise<PickedFile[]> {
  if (!isTauri()) return [];
  return invoke<PickedFile[]>('pick_files');
}

export async function pickFolder(title?: string): Promise<string | null> {
  if (!isTauri()) return null;
  return invoke<string | null>('pick_folder', { title: title ?? null });
}

export async function setCustomDataDir(newDir: string): Promise<void> {
  if (!isTauri()) return;
  await invoke('set_custom_data_dir', { newDir });
}

export async function revealInExplorer(path: string): Promise<void> {
  if (!isTauri()) return;
  await invoke('reveal_in_explorer', { path });
}

export async function exportDiagnosticLogs(targetDir: string): Promise<string> {
  if (!isTauri()) throw new Error('仅支持在桌面客户端内导出诊断日志');
  return invoke<string>('export_diagnostic_logs', { targetDir });
}

export async function setWindowGlass(dark: boolean, opacity: number): Promise<void> {
  if (!isTauri()) return;
  const clamped = Math.max(0, Math.min(255, Math.round(opacity)));
  await invoke('set_window_glass', { dark, opacity: clamped });
}

export async function subscribeDaemonEvents(
  handler: (event: string, payload: Record<string, unknown>) => void
): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<{ event: string; payload: Record<string, unknown> }>('daemon-event', (e) => {
    handler(e.payload.event, e.payload.payload ?? {});
  });
}

export async function subscribeFlushEvent(handler: () => void): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen('ui-before-unload-flush', () => handler());
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function formatRelativeTime(unixSecs: number): string {
  const now = Math.floor(Date.now() / 1000);
  const diff = Math.max(0, now - unixSecs);
  if (diff < 60) return '刚刚';
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  const d = new Date(unixSecs * 1000);
  const today = new Date();
  if (d.toDateString() === today.toDateString()) {
    return d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' });
  }
  return d.toLocaleDateString('zh-CN', { month: 'short', day: 'numeric' });
}
