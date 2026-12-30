import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import {
  AlertCircle,
  AlertTriangle,
  BookUser,
  CheckCircle2,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  Clock,
  Download,
  FileEdit,
  FolderPlus,
  Inbox,
  Info,
  Layers,
  List,
  Mail,
  MailOpen,
  Minus,
  PanelLeftClose,
  PanelLeftOpen,
  Paperclip,
  Pencil,
  PenSquare,
  Plus,
  RefreshCw,
  Reply,
  Search,
  Send,
  Settings,
  Square,
  Star,
  Trash2,
  Undo2,
  Users,
  X,
} from 'lucide-react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  daemonCall,
  formatRelativeTime,
  getBootstrapInfo,
  getMessageDetail,
  getSidebarCounts,
  getThreadMessages,
  isTauri,
  listAccounts,
  listDrafts,
  listFolders,
  queryMessages,
  searchMessages,
  setWindowGlass,
  subscribeDaemonEvents,
  subscribeFlushEvent,
} from './api';
import type {
  AccountSummary,
  AppConfig,
  DraftRow,
  FolderRow,
  MessageDetail,
  MessageListItem,
  ProviderPreset,
  SidebarCounts,
} from './types';
import { MessageView } from './components/MessageView';
import { ComposeModal } from './components/ComposeModal';
import { AccountModal } from './components/AccountModal';
import { SettingsModal } from './components/SettingsModal';
import { ContactsView } from './components/ContactsView';
import {
  loadSavedContacts,
  saveSavedContacts,
  type SavedContact,
} from './components/RecipientInput';
import { ContextMenu, type ContextMenuItem, type ContextMenuState } from './components/ContextMenu';

type NavScope = 'unified_inbox' | 'set_aside' | 'starred' | 'sent' | 'drafts' | 'trash' | 'contacts' | 'folder';

type ToastKind = 'success' | 'error' | 'warning' | 'info';
interface ToastItem {
  id: number;
  kind: ToastKind;
  text: string;
}

function inferToastKind(text: string): ToastKind {
  if (/失败|错误|无法|超时|拒收|异常/.test(text)) return 'error';
  if (/警告|超过|暂无/.test(text)) return 'warning';
  if (/成功|已完成|完成|已复制|已导出|已保存|已更新|已清空|已删除|已移至|已移除|已撤销|已添加|已信任|已加入|已开启|已关闭/.test(text)) return 'success';
  return 'info';
}

export default function App() {
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [glassStyle, setGlassStyle] = useState<'white-flow' | 'aurora' | 'minimal'>(() => {
    const saved = localStorage.getItem('seeyoumail.glassStyle');
    if (saved === 'aurora' || saved === 'minimal' || saved === 'white-flow') return saved;
    return 'white-flow';
  });
  const [glassIntensity, setGlassIntensity] = useState<number>(() => {
    const raw = Number(localStorage.getItem('seeyoumail.glassIntensity'));
    return Number.isFinite(raw) && raw >= 0 && raw <= 100 ? raw : 65;
  });
  const [floatingRail, setFloatingRail] = useState<boolean>(() => {
    return localStorage.getItem('seeyoumail.floatingRail') === 'true';
  });
  const [groupByCorrespondent, setGroupByCorrespondent] = useState<boolean>(() => {
    return localStorage.getItem('seeyoumail.groupByCorrespondent') === 'true';
  });
  const [autoMarkReadSecs, setAutoMarkReadSecs] = useState<number>(() => {
    const raw = localStorage.getItem('seeyoumail.autoMarkReadSecs');
    if (raw === null) return 0;
    const n = Number(raw);
    return Number.isFinite(n) ? n : 0;
  });
  const [railHovered, setRailHovered] = useState(false);
  const [dataDir, setDataDir] = useState('');
  const [portable, setPortable] = useState(false);
  const [providers, setProviders] = useState<ProviderPreset[]>([]);

  const [accounts, setAccounts] = useState<AccountSummary[]>([]);
  const [folders, setFolders] = useState<FolderRow[]>([]);
  const [counts, setCounts] = useState<SidebarCounts>({
    unified_unread: 0,
    set_aside_count: 0,
    starred_count: 0,
    drafts_count: 0,
    outbox_pending: 0,
  });

  const [scope, setScope] = useState<NavScope>('unified_inbox');
  const [activeFolderId, setActiveFolderId] = useState<string | null>(null);
  const [filter, setFilter] = useState<'all' | 'unread' | 'attachments'>('all');
  const [searchQuery, setSearchQuery] = useState('');
  const [messages, setMessages] = useState<MessageListItem[]>([]);
  const [drafts, setDrafts] = useState<DraftRow[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [threadDetails, setThreadDetails] = useState<MessageDetail[]>([]);
  const [syncing, setSyncing] = useState(false);
  const [syncingAccounts, setSyncingAccounts] = useState<Set<string>>(() => new Set());
  const [collapsedAccounts, setCollapsedAccounts] = useState<Set<string>>(() => {
    try {
      const raw = localStorage.getItem('seeyoumail.collapsedAccounts');
      if (raw) {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed)) return new Set(parsed.filter((x) => typeof x === 'string'));
      }
    } catch {
      // ignore
    }
    return new Set();
  });
  const toggleAccountCollapse = useCallback((accountId: string) => {
    setCollapsedAccounts((prev) => {
      const next = new Set(prev);
      if (next.has(accountId)) {
        next.delete(accountId);
      } else {
        next.add(accountId);
      }
      try {
        localStorage.setItem('seeyoumail.collapsedAccounts', JSON.stringify(Array.from(next)));
      } catch {
        // ignore
      }
      return next;
    });
  }, []);
  const [pullSyncHint, setPullSyncHint] = useState(false);
  const topWheelAccumRef = useRef(0);
  const lastWheelSyncAtRef = useRef(0);

  const [composeOpen, setComposeOpen] = useState(false);
  const [composeReplyTo, setComposeReplyTo] = useState<MessageDetail | null>(null);
  const [composeMode, setComposeMode] = useState<'new' | 'reply' | 'replyAll' | 'forward'>('new');
  const [composeInitialTo, setComposeInitialTo] = useState<string[]>([]);
  const [savedContacts, setSavedContacts] = useState<SavedContact[]>(() => loadSavedContacts());

  const handleSaveContact = useCallback(
    (email: string, note: string, originalEmail?: string) => {
      const cleanEmail = email.replace(/\s+/g, '').trim();
      if (!cleanEmail) return;
      const lowerNew = cleanEmail.toLowerCase();
      const lowerOld = originalEmail?.trim().toLowerCase();
      setSavedContacts((prev) => {
        const next = prev.filter((c) => {
          const lower = c.email.toLowerCase();
          return lower !== lowerNew && (!lowerOld || lower !== lowerOld);
        });
        next.unshift({ email: cleanEmail, note: note.trim(), updatedAt: Date.now() });
        saveSavedContacts(next);
        return next;
      });
    },
    []
  );

  const handleDeleteContacts = useCallback((emails: string[]) => {
    if (emails.length === 0) return;
    const removeSet = new Set(emails.map((e) => e.toLowerCase()));
    setSavedContacts((prev) => {
      const next = prev.filter((c) => !removeSet.has(c.email.toLowerCase()));
      saveSavedContacts(next);
      return next;
    });
  }, []);

  const handleComposeTo = useCallback((emails: string[]) => {
    setComposeMode('new');
    setComposeReplyTo(null);
    setComposeInitialTo(emails);
    setComposeOpen(true);
  }, []);
  const [accountModalOpen, setAccountModalOpen] = useState(false);
  const [editingAccount, setEditingAccount] = useState<AccountSummary | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);
  const [trashSelectMode, setTrashSelectMode] = useState(false);
  const [selectedTrashIds, setSelectedTrashIds] = useState<Set<string>>(new Set());
  const lastAutoReadIdRef = useRef<string | null>(null);
  const [readRetryTick, setReadRetryTick] = useState(0);
  const [trashDeleteDialog, setTrashDeleteDialog] = useState<{
    ids: string[];
    label: string;
    clearSelectionAfter?: boolean;
  } | null>(null);
  const [folderDialog, setFolderDialog] = useState<
    | { mode: 'create'; accountId: string; accountLabel: string }
    | { mode: 'rename'; folder: FolderRow }
    | null
  >(null);
  const [folderNameInput, setFolderNameInput] = useState('');
  const [folderDialogBusy, setFolderDialogBusy] = useState(false);
  const [folderDeleteDialog, setFolderDeleteDialog] = useState<FolderRow | null>(null);
  const [folderDeleteBusy, setFolderDeleteBusy] = useState(false);

  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const toastSeqRef = useRef(1);
  const [undoBanner, setUndoBanner] = useState<{ outboxId: string; left: number } | null>(null);

  const searchInputRef = useRef<HTMLInputElement>(null);
  const listParentRef = useRef<HTMLDivElement>(null);

  const dismissToast = useCallback((id: number) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const showToast = useCallback((text: string, explicitKind?: ToastKind) => {
    const kind = explicitKind ?? inferToastKind(text);
    const id = toastSeqRef.current++;
    setToasts((prev) => [...prev.slice(-2), { id, kind, text }]);
    const duration = kind === 'error' ? 5200 : kind === 'warning' ? 3800 : 2800;
    setTimeout(() => {
      setToasts((curr) => curr.filter((t) => t.id !== id));
    }, duration);
  }, []);

  // Glass visual style & intensity application
  useEffect(() => {
    document.documentElement.setAttribute('data-style', glassStyle);
    localStorage.setItem('seeyoumail.glassStyle', glassStyle);
  }, [glassStyle]);

  useEffect(() => {
    document.documentElement.style.setProperty(
      '--glass-intensity',
      String(glassIntensity / 100)
    );
    localStorage.setItem('seeyoumail.glassIntensity', String(glassIntensity));
    // Sync native OS Acrylic glass opacity so the desktop actually shows through the window frame
    const isDark = document.documentElement.classList.contains('dark');
    const alpha = glassStyle === 'minimal' ? 255 : Math.round((glassIntensity / 100) * 195);
    setWindowGlass(isDark, alpha).catch(() => {});
  }, [glassIntensity, glassStyle, config?.theme]);

  // Keep daemon config in sync with glass style & intensity so native notification cards match theme immediately
  useEffect(() => {
    if (!config) return;
    if (
      config.glass_style === glassStyle &&
      config.glass_intensity === glassIntensity
    ) {
      return;
    }
    const timer = window.setTimeout(() => {
      daemonCall<AppConfig>('config.update', {
        ...config,
        glass_style: glassStyle,
        glass_intensity: glassIntensity,
      })
        .then((saved) => setConfig(saved))
        .catch(() => {});
    }, 260);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [glassStyle, glassIntensity, config?.theme]);

  const [isDark, setIsDark] = useState(false);

  useEffect(() => {
    localStorage.setItem('seeyoumail.floatingRail', String(floatingRail));
  }, [floatingRail]);

  useEffect(() => {
    localStorage.setItem('seeyoumail.groupByCorrespondent', String(groupByCorrespondent));
  }, [groupByCorrespondent]);

  useEffect(() => {
    localStorage.setItem('seeyoumail.autoMarkReadSecs', String(autoMarkReadSecs));
  }, [autoMarkReadSecs]);

  const effectiveGrouping = groupByCorrespondent && !trashSelectMode;
  const isSentView =
    scope === 'sent' ||
    (scope === 'folder' &&
      folders.find((f) => f.id === activeFolderId)?.role === 'sent');

  const { displayedMessages, correspondentGroupIds, correspondentUnreadCounts } = useMemo(() => {
    const groupMap = new Map<string, string[]>();
    const unreadMap = new Map<string, number>();
    if (!effectiveGrouping) {
      return {
        displayedMessages: messages,
        correspondentGroupIds: groupMap,
        correspondentUnreadCounts: unreadMap,
      };
    }
    const items: MessageListItem[] = [];
    const keyToIndex = new Map<string, number>();
    for (const msg of messages) {
      const addrKey = (
        isSentView
          ? msg.to_display || msg.from_addr || msg.from_name || ''
          : msg.from_addr || msg.from_name || ''
      )
        .toLowerCase()
        .trim();
      const groupKey = `${msg.account_id}::${addrKey}`;
      const existingIdx = keyToIndex.get(groupKey);
      if (existingIdx === undefined) {
        keyToIndex.set(groupKey, items.length);
        items.push({ ...msg });
        groupMap.set(msg.id, [msg.id]);
        unreadMap.set(msg.id, msg.is_read ? 0 : 1);
      } else {
        const rep = items[existingIdx];
        const ids = groupMap.get(rep.id)!;
        ids.push(msg.id);
        rep.thread_count = (rep.thread_count || 1) + (msg.thread_count || 1);
        if (!msg.is_read) {
          rep.is_read = false;
          unreadMap.set(rep.id, (unreadMap.get(rep.id) ?? 0) + 1);
        }
        if (msg.has_attachments) rep.has_attachments = true;
        if (msg.is_starred) rep.is_starred = true;
        if (msg.is_set_aside) rep.is_set_aside = true;
      }
    }
    return {
      displayedMessages: items,
      correspondentGroupIds: groupMap,
      correspondentUnreadCounts: unreadMap,
    };
  }, [messages, effectiveGrouping, isSentView]);

  // Theme application
  useEffect(() => {
    const theme = config?.theme ?? 'system';
    const root = document.documentElement;
    const apply = (dark: boolean) => {
      root.classList.toggle('dark', dark);
      setIsDark(dark);
    };
    if (theme === 'dark') {
      apply(true);
    } else if (theme === 'light') {
      apply(false);
    } else {
      const mq = window.matchMedia('(prefers-color-scheme: dark)');
      apply(mq.matches);
      const listener = (e: MediaQueryListEvent) => apply(e.matches);
      mq.addEventListener('change', listener);
      return () => mq.removeEventListener('change', listener);
    }
  }, [config?.theme]);

  const threaded = (config?.view_mode ?? 'threaded') === 'threaded';
  const compact = (config?.density ?? 'comfortable') === 'compact';

  const refreshSeqRef = useRef(0);
  const refreshMetaAndList = useCallback(async () => {
    const seq = ++refreshSeqRef.current;
    const [accs, fls, cnt, drf] = await Promise.all([
      listAccounts(),
      listFolders(),
      getSidebarCounts(),
      listDrafts(),
    ]);
    if (seq !== refreshSeqRef.current) return;
    setAccounts(accs);
    setFolders(fls);
    setCounts(cnt);
    setDrafts(drf);

    if (scope === 'drafts' || scope === 'contacts') {
      setMessages([]);
      return;
    }

    const trimmed = searchQuery.trim();
    const list = trimmed
      ? await searchMessages(trimmed)
      : await queryMessages({
          scope,
          folderId: activeFolderId,
          filter,
          threaded,
        });
    if (seq !== refreshSeqRef.current) return;
    setMessages(list);
  }, [scope, activeFolderId, filter, threaded, searchQuery]);

  const refreshRef = useRef(refreshMetaAndList);
  refreshRef.current = refreshMetaAndList;

  // Initial bootstrap
  useEffect(() => {
    getBootstrapInfo().then((info) => {
      setConfig(info.config);
      setDataDir(info.data_dir);
      setPortable(info.portable);
      setProviders(info.providers);
      if (info.startup_args.compose) {
        setComposeMode('new');
        setComposeReplyTo(null);
        setComposeOpen(true);
      }
      if (info.startup_args.open_message_id) {
        setSelectedId(info.startup_args.open_message_id);
      }
    });
  }, []);

  useEffect(() => {
    refreshMetaAndList();
  }, [refreshMetaAndList]);

  const messagesRef = useRef(messages);
  messagesRef.current = messages;
  const displayedMessagesRef = useRef(displayedMessages);
  displayedMessagesRef.current = displayedMessages;
  const correspondentGroupIdsRef = useRef(correspondentGroupIds);
  correspondentGroupIdsRef.current = correspondentGroupIds;

  const selectedLoadKey = useMemo(() => {
    if (!selectedId) return '';
    if (effectiveGrouping) {
      const ids = correspondentGroupIds.get(selectedId);
      if (ids && ids.length > 1) {
        return `g:${ids.slice(0, 20).join('|')}`;
      }
    }
    return `s:${threaded ? 't' : 'f'}:${selectedId}`;
  }, [selectedId, effectiveGrouping, correspondentGroupIds, threaded]);

  // Load selected message or thread conversation (only when the selected ID/group actually changes)
  useEffect(() => {
    if (!selectedId || !selectedLoadKey) {
      setThreadDetails([]);
      return;
    }
    let cancelled = false;
    (async () => {
      const groupIds = effectiveGrouping ? correspondentGroupIdsRef.current.get(selectedId) : undefined;
      const item = messagesRef.current.find((m) => m.id === selectedId);
      if (groupIds && groupIds.length > 1) {
        const slice = groupIds.slice(0, 20);
        const results = await Promise.all(slice.map((id) => getMessageDetail(id)));
        const valid = results.filter((d): d is MessageDetail => Boolean(d));
        if (!cancelled) setThreadDetails(valid);
      } else if (threaded && item && item.thread_count > 1) {
        const list = await getThreadMessages(item.thread_key);
        if (!cancelled) setThreadDetails(list);
      } else {
        const detail = await getMessageDetail(selectedId);
        if (!cancelled) setThreadDetails(detail ? [detail] : []);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [selectedLoadKey, selectedId, threaded, effectiveGrouping]);

  // Reset manual-unread guard whenever the user selects a different email
  useEffect(() => {
    if (lastAutoReadIdRef.current && lastAutoReadIdRef.current !== selectedId) {
      lastAutoReadIdRef.current = null;
    }
  }, [selectedId]);

  // Derived flag: whether the currently selected email (in list or loaded thread detail) is unread.
  // Using a reactive value ensures opening an email from a Windows notification (before `messages`
  // or `threadDetails` finish loading) still triggers auto-mark-read once data arrives.
  const selectedHasUnread = useMemo(() => {
    if (!selectedId) return false;
    const displayItem =
      displayedMessages.find((m) => m.id === selectedId) ??
      messages.find((m) => m.id === selectedId);
    if (displayItem) return !displayItem.is_read;
    return threadDetails.some((d) => !d.is_read);
  }, [selectedId, displayedMessages, messages, threadDetails]);

  // Auto mark the currently selected unread email (or merged group / thread) as read after configured delay.
  // If the user explicitly clicked "Mark as unread" while on this email, keep it unread
  // until they click the email again (readRetryTick increments) or switch away and back.
  useEffect(() => {
    if (!selectedId || autoMarkReadSecs < 0) return;
    if (lastAutoReadIdRef.current === selectedId) return;
    if (!selectedHasUnread) return;

    const targetSelectedId = selectedId;
    const timer = window.setTimeout(async () => {
      if (lastAutoReadIdRef.current === targetSelectedId) return;
      lastAutoReadIdRef.current = targetSelectedId;

      const groupIds = effectiveGrouping
        ? correspondentGroupIdsRef.current.get(targetSelectedId)
        : undefined;
      const seedIds = new Set<string>(
        groupIds && groupIds.length > 0 ? groupIds : [targetSelectedId]
      );
      const unreadSeedItems = messagesRef.current.filter(
        (m) => seedIds.has(m.id) && !m.is_read
      );
      const idSet = new Set<string>(unreadSeedItems.map((m) => m.id));
      if (idSet.size === 0) {
        idSet.add(targetSelectedId);
      }
      if (threaded) {
        const threadKeys = new Set<string>();
        for (const item of unreadSeedItems) {
          if (item.thread_count > 1 && item.thread_key) {
            threadKeys.add(item.thread_key);
          }
        }
        if (threadKeys.size > 0) {
          const lists = await Promise.all(
            Array.from(threadKeys).map((k) => getThreadMessages(k).catch(() => []))
          );
          for (const list of lists) {
            for (const d of list) {
              if (!d.is_read) idSet.add(d.id);
            }
          }
        }
      }
      const allIds = Array.from(idSet);
      setMessages((prev) =>
        prev.map((m) => (idSet.has(m.id) ? { ...m, is_read: true } : m))
      );
      setThreadDetails((prev) =>
        prev.map((m) => (idSet.has(m.id) ? { ...m, is_read: true } : m))
      );
      try {
        await daemonCall('message.mark_read', {
          message_ids: allIds,
          value: true,
        });
        refreshRef.current();
      } catch {
        // ignore transient errors
      }
    }, autoMarkReadSecs * 1000);

    return () => window.clearTimeout(timer);
  }, [selectedId, selectedHasUnread, autoMarkReadSecs, readRetryTick, effectiveGrouping, threaded]);

  // Subscribe to daemon real-time events (single subscription with live refreshRef)
  useEffect(() => {
    let active = true;
    let unlistenDaemon: (() => void) | undefined;
    let unlistenFlush: (() => void) | undefined;
    let dbRefreshTimer: number | null = null;
    const scheduleRefresh = () => {
      if (dbRefreshTimer !== null) return;
      dbRefreshTimer = window.setTimeout(() => {
        dbRefreshTimer = null;
        if (active) refreshRef.current();
      }, 250);
    };

    subscribeDaemonEvents((event, payload) => {
      if (!active) return;
      if (event === 'event.db_changed' || event === 'event.new_mail') {
        scheduleRefresh();
      } else if (event === 'event.sync_progress') {
        const phase = String(payload.phase ?? '');
        const accId = typeof payload.account_id === 'string' ? payload.account_id : '';
        const msg = typeof payload.message === 'string' ? payload.message : '';
        if (phase === 'done') {
          setSyncing(false);
          if (accId === 'all') {
            setSyncingAccounts(new Set());
          } else if (accId) {
            setSyncingAccounts((prev) => {
              if (!prev.has(accId)) return prev;
              const next = new Set(prev);
              next.delete(accId);
              return next;
            });
          }
          if (msg) {
            showToast(msg, msg.includes('暂无启用') ? 'warning' : 'success');
          }
        } else if (phase === 'error') {
          setSyncing(false);
          if (accId) {
            setSyncingAccounts((prev) => {
              if (!prev.has(accId)) return prev;
              const next = new Set(prev);
              next.delete(accId);
              return next;
            });
          }
          showToast(`同步失败：${msg || '请检查网络、代理或授权码设置'}`, 'error');
        } else if (phase === 'idle') {
          setSyncing(false);
          if (accId) {
            setSyncingAccounts((prev) => {
              if (!prev.has(accId)) return prev;
              const next = new Set(prev);
              next.delete(accId);
              return next;
            });
          }
        } else {
          setSyncing(true);
          if (accId && accId !== 'all') {
            setSyncingAccounts((prev) => {
              if (prev.has(accId)) return prev;
              const next = new Set(prev);
              next.add(accId);
              return next;
            });
          }
        }
      } else if (event === 'event.otp_detected') {
        showToast(`检测到验证码：${String(payload.code ?? '')}`, 'info');
      } else if (event === 'event.window_command') {
        if (payload.compose) {
          setComposeMode('new');
          setComposeReplyTo(null);
          setComposeOpen(true);
        }
        if (typeof payload.open_message_id === 'string') {
          const msgId = payload.open_message_id;
          lastAutoReadIdRef.current = null;
          setScope('unified_inbox');
          setActiveFolderId(null);
          setSelectedId(msgId);
          setReadRetryTick((t) => t + 1);
          refreshRef.current();
        }
      }
    }).then((fn) => {
      if (active) {
        unlistenDaemon = fn;
      } else {
        fn();
      }
    });

    subscribeFlushEvent(() => {
      // Save any active state silently before delayed exit
    }).then((fn) => {
      if (active) {
        unlistenFlush = fn;
      } else {
        fn();
      }
    });

    return () => {
      active = false;
      if (dbRefreshTimer !== null) window.clearTimeout(dbRefreshTimer);
      unlistenDaemon?.();
      unlistenFlush?.();
    };
  }, [showToast]);

  // Undo-send countdown timer
  useEffect(() => {
    if (!undoBanner) return;
    if (undoBanner.left <= 0) {
      setUndoBanner(null);
      return;
    }
    const t = setTimeout(() => {
      setUndoBanner((prev) => (prev ? { ...prev, left: prev.left - 1 } : null));
    }, 1000);
    return () => clearTimeout(t);
  }, [undoBanner]);

  const handleUndoSend = async () => {
    if (!undoBanner) return;
    try {
      const res = await daemonCall<{ cancelled: boolean }>('outbox.undo', {
        outbox_id: undoBanner.outboxId,
      });
      setUndoBanner(null);
      showToast(res.cancelled ? '已撤销发送' : '邮件已在发送中，无法撤回');
    } catch (e) {
      showToast(`撤回失败：${String(e)}`);
    }
  };

  // Global keyboard shortcuts (C, R, A, F, L, S, Delete, J/K, Ctrl+K)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement)?.tagName;
      const typing = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        searchInputRef.current?.focus();
        return;
      }
      if (typing || composeOpen || accountModalOpen || settingsOpen) return;

      const idx = messages.findIndex((m) => m.id === selectedId);
      const current = threadDetails[threadDetails.length - 1];

      switch (e.key.toLowerCase()) {
        case 'c':
          setComposeMode('new');
          setComposeReplyTo(null);
          setComposeOpen(true);
          break;
        case 'j':
          if (idx < messages.length - 1) setSelectedId(messages[idx + 1].id);
          else if (idx === -1 && messages.length > 0) setSelectedId(messages[0].id);
          break;
        case 'k':
          if (idx > 0) setSelectedId(messages[idx - 1].id);
          break;
        case 'r':
          if (current) {
            setComposeMode('reply');
            setComposeReplyTo(current);
            setComposeOpen(true);
          }
          break;
        case 'f':
          if (current) {
            setComposeMode('forward');
            setComposeReplyTo(current);
            setComposeOpen(true);
          }
          break;
        case 's':
          if (current) {
            daemonCall('message.toggle_star', {
              message_ids: [current.id],
              value: !current.is_starred,
            }).then(refreshMetaAndList);
          }
          break;
        case 'l':
          if (current) {
            daemonCall('message.set_aside', {
              message_id: current.id,
              is_set_aside: !current.is_set_aside,
              note: null,
            }).then(refreshMetaAndList);
          }
          break;
        case 'delete':
          if (current) {
            daemonCall('message.delete', {
              message_ids: [current.id],
              permanent: false,
            }).then(refreshMetaAndList);
          }
          break;
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    messages,
    selectedId,
    threadDetails,
    composeOpen,
    accountModalOpen,
    settingsOpen,
    refreshMetaAndList,
  ]);

  const rowVirtualizer = useVirtualizer({
    count: displayedMessages.length,
    getScrollElement: () => listParentRef.current,
    estimateSize: () => (compact ? 64 : 88),
    overscan: 8,
  });

  const foldersByAccount = useMemo(() => {
    const map = new Map<string, FolderRow[]>();
    for (const f of folders) {
      // Hide empty IMAP virtual container folders like "[Gmail]"
      if (f.remote_name.trim().toLowerCase() === '[gmail]' && f.total_count === 0) {
        continue;
      }
      const arr = map.get(f.account_id) ?? [];
      const decodedName = decodeImapUtf7(f.display_name || f.remote_name);
      const display_name = decodedName.split(/[/.]/).pop() || decodedName;
      const item: FolderRow = { ...f, display_name };

      if (item.role) {
        const dupIdx = arr.findIndex((existing) => existing.role === item.role);
        if (dupIdx !== -1) {
          const existing = arr[dupIdx];
          const existingIsRemote = existing.remote_name.includes('/');
          const currentIsRemote = item.remote_name.includes('/');
          const preferCurrent =
            item.total_count > existing.total_count ||
            (item.total_count === existing.total_count && currentIsRemote && !existingIsRemote);
          if (preferCurrent) {
            arr[dupIdx] = item;
          }
          map.set(f.account_id, arr);
          continue;
        }
      }
      arr.push(item);
      map.set(f.account_id, arr);
    }
    return map;
  }, [folders]);

  const toggleViewMode = async () => {
    if (!config) return;
    const next: AppConfig = {
      ...config,
      view_mode: config.view_mode === 'threaded' ? 'flat' : 'threaded',
    };
    setConfig(next);
    daemonCall('config.update', next).catch(() => {});
  };

  const toggleGroupByCorrespondent = () => {
    setGroupByCorrespondent((prev) => {
      const next = !prev;
      showToast(
        next ? '已开启：相同发件人/收件人自动合并' : '已关闭：按单封或主题会话显示'
      );
      return next;
    });
  };

  const toggleDensity = async () => {
    if (!config) return;
    const next: AppConfig = {
      ...config,
      density: config.density === 'comfortable' ? 'compact' : 'comfortable',
    };
    setConfig(next);
    daemonCall('config.update', next).catch(() => {});
  };

  const updateSyncDraftsRemote = async (syncDraftsRemote: boolean) => {
    if (!config) return;
    const next: AppConfig = {
      ...config,
      sync_drafts_remote: syncDraftsRemote,
    };
    setConfig(next);
    try {
      await daemonCall('config.update', next);
    } catch (e) {
      showToast(`保存草稿同步偏好失败：${String(e)}`);
    }
  };

  useEffect(() => {
    setTrashSelectMode(false);
    setSelectedTrashIds(new Set());
  }, [scope]);

  useEffect(() => {
    if (!trashSelectMode) return;
    const validIds = new Set(messages.map((m) => m.id));
    setSelectedTrashIds((prev) => {
      let changed = false;
      const next = new Set<string>();
      for (const id of prev) {
        if (validIds.has(id)) {
          next.add(id);
        } else {
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, [trashSelectMode, messages]);

  const resolveAllMemberIds = async (msg: MessageListItem): Promise<string[]> => {
    const idSet = new Set<string>([msg.id]);
    const groupIds = effectiveGrouping ? correspondentGroupIds.get(msg.id) : undefined;
    const seedItems: MessageListItem[] = [];
    if (groupIds && groupIds.length > 0) {
      const gSet = new Set(groupIds);
      for (const m of messages) {
        if (gSet.has(m.id)) {
          idSet.add(m.id);
          seedItems.push(m);
        }
      }
      for (const gid of groupIds) idSet.add(gid);
    } else {
      seedItems.push(msg);
    }
    if (threaded) {
      const threadKeys = new Set<string>();
      for (const item of seedItems) {
        if (item.thread_count > 1 && item.thread_key) {
          threadKeys.add(item.thread_key);
        }
      }
      if (threadKeys.size > 0) {
        const lists = await Promise.all(
          Array.from(threadKeys).map((k) => getThreadMessages(k).catch(() => []))
        );
        for (const list of lists) {
          for (const d of list) idSet.add(d.id);
        }
      }
    }
    return Array.from(idSet);
  };

  const handleBatchMarkRead = async (ids: string[], isRead: boolean, clearAfter = false) => {
    if (ids.length === 0) return;
    try {
      await daemonCall('message.mark_read', {
        message_ids: ids,
        value: isRead,
      });
      if (!isRead && selectedId) {
        const currentGroup = effectiveGrouping
          ? correspondentGroupIdsRef.current.get(selectedId)
          : undefined;
        const currentSet = new Set<string>([
          selectedId,
          ...(currentGroup ?? []),
          ...threadDetails.map((d) => d.id),
        ]);
        if (ids.some((id) => currentSet.has(id))) {
          lastAutoReadIdRef.current = selectedId;
        }
      }
      const idSet = new Set(ids);
      setMessages((prev) =>
        prev.map((m) => (idSet.has(m.id) ? { ...m, is_read: isRead } : m))
      );
      setThreadDetails((prev) =>
        prev.map((m) => (idSet.has(m.id) ? { ...m, is_read: isRead } : m))
      );
      if (clearAfter) {
        setSelectedTrashIds(new Set());
        setTrashSelectMode(false);
      }
      showToast(
        ids.length > 1
          ? `已将 ${ids.length} 封邮件标为${isRead ? '已读' : '未读'}`
          : `已标为${isRead ? '已读' : '未读'}`
      );
      refreshMetaAndList();
    } catch (e) {
      showToast(`标记失败：${String(e)}`);
    }
  };

  const openCustomContextMenu = useCallback((x: number, y: number, items: ContextMenuItem[]) => {
    setContextMenu({ x, y, items });
  }, []);

  const handleRowContextMenu = (e: React.MouseEvent, msg: MessageListItem) => {
    e.preventDefault();
    e.stopPropagation();
    const groupIds = effectiveGrouping ? correspondentGroupIds.get(msg.id) : undefined;
    const targetIds = groupIds && groupIds.length > 1 ? groupIds : [msg.id];
    const isGroup = targetIds.length > 1;
    const items: ContextMenuItem[] = [
      {
        label: '打开阅读',
        icon: <MailOpen className="h-3.5 w-3.5" />,
        onClick: () => {
          if (msg.id === selectedId && lastAutoReadIdRef.current === msg.id) {
            lastAutoReadIdRef.current = null;
            setReadRetryTick((t) => t + 1);
          } else {
            setSelectedId(msg.id);
          }
        },
      },
      {
        label: isGroup
          ? msg.is_read
            ? `整组标为未读 (${targetIds.length} 封)`
            : `整组标为已读 (${targetIds.length} 封)`
          : msg.is_read
            ? '标为未读'
            : '标为已读',
        icon: msg.is_read ? <Mail className="h-3.5 w-3.5" /> : <MailOpen className="h-3.5 w-3.5" />,
        dividerBefore: true,
        onClick: async () => {
          const allIds = await resolveAllMemberIds(msg);
          await handleBatchMarkRead(allIds, !msg.is_read);
        },
      },
      {
        label: msg.is_starred ? '取消星标' : '添加星标',
        icon: <Star className={`h-3.5 w-3.5 ${msg.is_starred ? 'fill-amber-400 text-amber-400' : ''}`} />,
        onClick: async () => {
          await daemonCall('message.toggle_star', {
            message_ids: [msg.id],
            value: !msg.is_starred,
          });
          refreshMetaAndList();
        },
      },
      {
        label: msg.is_set_aside ? '移出稍后处理' : '稍后处理',
        icon: <Clock className="h-3.5 w-3.5" />,
        onClick: async () => {
          await daemonCall('message.set_aside', {
            message_id: msg.id,
            is_set_aside: !msg.is_set_aside,
            note: msg.set_aside_note ?? null,
          });
          refreshMetaAndList();
        },
      },
      {
        label: '回复',
        icon: <Reply className="h-3.5 w-3.5" />,
        dividerBefore: true,
        onClick: async () => {
          const detail = await getMessageDetail(msg.id);
          if (detail) {
            setComposeMode('reply');
            setComposeReplyTo(detail);
            setComposeOpen(true);
          }
        },
      },
      {
        label: scope === 'trash' ? '彻底删除…' : '移至已删除',
        icon: <Trash2 className="h-3.5 w-3.5" />,
        danger: true,
        dividerBefore: true,
        onClick: async () => {
          if (scope === 'trash') {
            requestTrashDelete(targetIds, isGroup ? `选中的 ${targetIds.length} 封邮件` : `「${msg.subject || '(无主题)'}」`);
          } else {
            await daemonCall('message.delete', {
              message_ids: targetIds,
              permanent: false,
            });
            if (selectedId && targetIds.includes(selectedId)) {
              setSelectedId(null);
              setThreadDetails([]);
            }
            showToast(isGroup ? `已将 ${targetIds.length} 封邮件移至已删除` : '已移至已删除');
            refreshMetaAndList();
          }
        },
      },
    ];
    openCustomContextMenu(e.clientX, e.clientY, items);
  };

  const toggleTrashSelect = (id: string) => {
    setSelectedTrashIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
  };

  const toggleSelectAllTrash = () => {
    if (selectedTrashIds.size === messages.length && messages.length > 0) {
      setSelectedTrashIds(new Set());
    } else {
      setSelectedTrashIds(new Set(messages.map((m) => m.id)));
    }
  };

  const requestTrashDelete = (ids: string[], label: string, clearSelectionAfter = false) => {
    if (ids.length === 0) return;
    setTrashDeleteDialog({ ids, label, clearSelectionAfter });
  };

  const handleConfirmTrashDelete = async (syncRemote: boolean) => {
    if (!trashDeleteDialog) return;
    const { ids, clearSelectionAfter } = trashDeleteDialog;
    setTrashDeleteDialog(null);
    try {
      await daemonCall('message.delete', {
        message_ids: ids,
        permanent: true,
        sync_remote: syncRemote,
      });
      if (selectedId && ids.includes(selectedId)) {
        setSelectedId(null);
        setThreadDetails([]);
      }
      if (clearSelectionAfter) {
        setSelectedTrashIds(new Set());
        setTrashSelectMode(false);
      } else {
        setSelectedTrashIds((prev) => {
          const next = new Set(prev);
          for (const id of ids) next.delete(id);
          return next;
        });
      }
      showToast(
        syncRemote
          ? `已彻底删除 ${ids.length} 封邮件（同步删除远端）`
          : `已仅删除本地 ${ids.length} 封邮件`
      );
      refreshMetaAndList();
    } catch (e) {
      showToast(`删除失败：${String(e)}`);
    }
  };

  const handleDeleteDraft = async (draftId: string) => {
    try {
      await daemonCall('draft.delete', { draft_id: draftId });
      showToast('已删除草稿');
      refreshMetaAndList();
    } catch (e) {
      showToast(`删除草稿失败：${String(e)}`);
    }
  };

  const handleEmptyTrash = () => {
    if (messages.length === 0) return;
    requestTrashDelete(
      messages.map((m) => m.id),
      `「已删除」中的全部 ${messages.length} 封邮件`,
      true
    );
  };

  const handleRemoveAccount = async (acc: AccountSummary) => {
    const ok = window.confirm(
      `确定要移除账号「${acc.display_name || acc.email} (${acc.email})」吗？\n\n这会删除本地缓存的该账号邮件与系统凭据库中的授权信息，不会影响远端邮箱数据。`
    );
    if (!ok) return;
    try {
      await daemonCall('account.remove', { account_id: acc.id });
      showToast(`已移除账号：${acc.email}`);
      setSelectedId(null);
      setThreadDetails([]);
      refreshMetaAndList();
    } catch (e) {
      showToast(`移除账号失败：${String(e)}`);
    }
  };

  const folderSyncAtRef = useRef<Map<string, number>>(new Map());
  const syncFolderOnDemand = useCallback((folderId: string, force = false) => {
    const now = Date.now();
    const last = folderSyncAtRef.current.get(folderId) ?? 0;
    if (!force && now - last < 15_000) return;
    folderSyncAtRef.current.set(folderId, now);
    daemonCall('sync.trigger', { folder_id: folderId }).catch(() => {});
  }, []);

  const syncAccount = async (acc: AccountSummary) => {
    setSyncingAccounts((prev) => {
      const next = new Set(prev);
      next.add(acc.id);
      return next;
    });
    try {
      await daemonCall('sync.trigger', { account_id: acc.id });
      showToast(`正在同步「${acc.display_name || acc.email}」（含远端文件夹）…`);
    } catch (e) {
      setSyncingAccounts((prev) => {
        const next = new Set(prev);
        next.delete(acc.id);
        return next;
      });
      showToast(`同步失败：${String(e)}`);
    }
  };

  const openCreateFolderDialog = (acc: AccountSummary) => {
    setFolderNameInput('');
    setFolderDialog({
      mode: 'create',
      accountId: acc.id,
      accountLabel: acc.display_name || acc.email,
    });
  };

  const openRenameFolderDialog = (folder: FolderRow) => {
    setFolderNameInput(folder.display_name);
    setFolderDialog({ mode: 'rename', folder });
  };

  const handleSubmitFolderDialog = async () => {
    if (!folderDialog || folderDialogBusy) return;
    const name = folderNameInput.trim();
    if (!name) {
      showToast('请输入文件夹名称', 'warning');
      return;
    }
    setFolderDialogBusy(true);
    try {
      if (folderDialog.mode === 'create') {
        await daemonCall('folder.create', {
          account_id: folderDialog.accountId,
          name,
        });
        showToast(`已创建自定义文件夹「${name}」并同步至远端`, 'success');
      } else {
        await daemonCall('folder.rename', {
          folder_id: folderDialog.folder.id,
          new_name: name,
        });
        showToast(`已将文件夹重命名为「${name}」并同步至远端`, 'success');
      }
      setFolderDialog(null);
      setFolderNameInput('');
      refreshMetaAndList();
    } catch (e) {
      showToast(`操作失败：${String(e)}`, 'error');
    } finally {
      setFolderDialogBusy(false);
    }
  };

  const handleConfirmFolderDelete = async () => {
    if (!folderDeleteDialog || folderDeleteBusy) return;
    const target = folderDeleteDialog;
    setFolderDeleteBusy(true);
    try {
      await daemonCall('folder.delete', { folder_id: target.id });
      if (scope === 'folder' && activeFolderId === target.id) {
        setScope('unified_inbox');
        setActiveFolderId(null);
        setSelectedId(null);
        setThreadDetails([]);
      }
      setFolderDeleteDialog(null);
      showToast(`已删除自定义文件夹「${target.display_name}」并同步至远端`, 'success');
      refreshMetaAndList();
    } catch (e) {
      showToast(`删除文件夹失败：${String(e)}`, 'error');
    } finally {
      setFolderDeleteBusy(false);
    }
  };

  const handleFolderContextMenu = (e: React.MouseEvent, folder: FolderRow) => {
    e.preventDefault();
    e.stopPropagation();
    const items: ContextMenuItem[] = [
      {
        label: '同步此文件夹',
        icon: <RefreshCw className="h-3.5 w-3.5" />,
        onClick: () => {
          syncFolderOnDemand(folder.id, true);
          showToast(`正在同步「${folder.display_name}」…`);
        },
      },
    ];
    if (!folder.role) {
      items.push(
        {
          label: '重命名文件夹',
          icon: <Pencil className="h-3.5 w-3.5" />,
          dividerBefore: true,
          onClick: () => openRenameFolderDialog(folder),
        },
        {
          label: '删除文件夹…',
          icon: <Trash2 className="h-3.5 w-3.5" />,
          danger: true,
          onClick: () => setFolderDeleteDialog(folder),
        }
      );
    }
    openCustomContextMenu(e.clientX, e.clientY, items);
  };

  const triggerSync = async () => {
    setSyncing(true);
    try {
      if (scope === 'folder' && activeFolderId) {
        folderSyncAtRef.current.set(activeFolderId, Date.now());
        await daemonCall('sync.trigger', { folder_id: activeFolderId });
        showToast('正在同步当前远端目录…');
      } else {
        await daemonCall('sync.trigger', {});
        showToast('正在后台同步全部账号…');
      }
    } catch (e) {
      showToast(`同步失败：${String(e)}`);
    } finally {
      setTimeout(() => setSyncing(false), 1200);
    }
  };

  const handleListWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    const el = listParentRef.current;
    if (!el || scope === 'drafts') return;
    if (el.scrollTop <= 0 && e.deltaY < 0) {
      topWheelAccumRef.current += Math.abs(e.deltaY);
      const now = Date.now();
      if (topWheelAccumRef.current >= 120 && !syncing && now - lastWheelSyncAtRef.current > 3500) {
        topWheelAccumRef.current = 0;
        lastWheelSyncAtRef.current = now;
        setPullSyncHint(true);
        triggerSync().finally(() => {
          setTimeout(() => setPullSyncHint(false), 1400);
        });
      } else if (topWheelAccumRef.current >= 40) {
        setPullSyncHint(true);
      }
    } else if (e.deltaY > 0) {
      topWheelAccumRef.current = 0;
      if (!syncing) setPullSyncHint(false);
    }
  };

  const sidebarCollapsed = floatingRail && !railHovered;
  const sidebarNavRef = useRef<HTMLElement>(null);

  useEffect(() => {
    if (sidebarCollapsed && sidebarNavRef.current) {
      sidebarNavRef.current.scrollTop = 0;
    }
  }, [sidebarCollapsed]);

  return (
    <div
      onContextMenu={(e) => {
        const tag = (e.target as HTMLElement)?.tagName;
        if (tag === 'INPUT' || tag === 'TEXTAREA') return;
        e.preventDefault();
      }}
      className="lg-root flex h-screen w-screen flex-col overflow-hidden text-slate-900 dark:text-slate-100"
    >
      <div className="lg-blob b1" />
      <div className="lg-blob b2" />
      <div className="lg-blob b3" />
      {/* Custom glass title bar (native frame removed) */}
      <div
        data-tauri-drag-region
        className="relative z-20 flex h-9 shrink-0 items-center justify-between pl-4 text-[11px] font-medium text-slate-600 dark:text-slate-300"
      >
        <span data-tauri-drag-region className="pointer-events-none select-none">
          SeeYouMail · 思邮
        </span>
        <div className="flex h-full items-stretch">
          <button
            onClick={() => isTauri() && getCurrentWindow().minimize()}
            className="flex w-11 items-center justify-center hover:bg-white/40 dark:hover:bg-white/10"
          >
            <Minus className="h-3.5 w-3.5" />
          </button>
          <button
            onClick={() => isTauri() && getCurrentWindow().toggleMaximize()}
            className="flex w-11 items-center justify-center hover:bg-white/40 dark:hover:bg-white/10"
          >
            <Square className="h-3 w-3" />
          </button>
          <button
            onClick={() => isTauri() && getCurrentWindow().close()}
            className="flex w-11 items-center justify-center hover:bg-rose-500 hover:text-white"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      </div>
      <div className="relative z-10 flex min-h-0 flex-1 gap-2.5 px-2.5 pb-2.5">
      {/* 1. Left Frosted Glass Navigation Sidebar (Single DOM smooth hover-expand) */}
      <div className={`relative shrink-0 transition-[width] duration-300 ease-[cubic-bezier(0.22,1,0.36,1)] ${floatingRail ? 'w-[62px]' : 'w-[216px]'}`}>
      <aside
        onMouseEnter={() => floatingRail && setRailHovered(true)}
        onMouseLeave={() => floatingRail && setRailHovered(false)}
        className={`glass-sidebar flex h-full flex-col overflow-hidden rounded-2xl transition-[width,box-shadow] duration-300 ease-[cubic-bezier(0.22,1,0.36,1)] ${
          floatingRail
            ? railHovered
              ? 'absolute inset-y-0 left-0 z-40 w-[216px] shadow-2xl'
              : 'relative z-10 w-[62px]'
            : 'relative z-10 w-[216px]'
        }`}
      >
        <div className="flex w-[216px] items-center justify-between px-3.5 pb-3 pt-4">
          <div className="flex items-center gap-2.5">
            <button
              onClick={triggerSync}
              title={syncing ? '正在同步邮箱…' : '后台守护正常 · 点击立即同步'}
              className="relative flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-blue-600 to-sky-500 text-xs font-bold text-white shadow-sm transition hover:opacity-95"
            >
              {syncing ? <RefreshCw className="h-4 w-4 animate-spin" /> : '思'}
              {sidebarCollapsed && (
                <span
                  className={`absolute -right-0.5 -top-0.5 h-2.5 w-2.5 rounded-full ring-2 ring-white/90 dark:ring-[#221f28] ${
                    syncing ? 'bg-amber-300' : 'bg-emerald-400'
                  }`}
                />
              )}
            </button>
            <div className={`whitespace-nowrap transition-opacity duration-200 ${sidebarCollapsed ? 'opacity-0' : 'opacity-100 delay-75'}`}>
              <div className="text-sm font-bold leading-none tracking-tight">SeeYouMail</div>
              <div className="mt-0.5 text-[10px] text-slate-500 dark:text-slate-400">
                后台常驻 ≤ 5 MB
              </div>
            </div>
          </div>
          <div className={`flex items-center gap-0.5 transition-opacity duration-150 ${sidebarCollapsed ? 'pointer-events-none opacity-0' : 'opacity-100 delay-100'}`}>
            <button
              onClick={triggerSync}
              title="立即同步"
              className="rounded-lg p-1.5 text-slate-500 hover:bg-black/5 dark:hover:bg-white/10"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${syncing ? 'animate-spin text-brand-600' : ''}`} />
            </button>
            <button
              onClick={() => setFloatingRail((v) => !v)}
              title={floatingRail ? '固定展开侧边栏' : '切换为悬浮菜单栏'}
              className="rounded-lg p-1.5 text-slate-500 hover:bg-black/5 dark:hover:bg-white/10"
            >
              {floatingRail ? <PanelLeftOpen className="h-3.5 w-3.5" /> : <PanelLeftClose className="h-3.5 w-3.5" />}
            </button>
          </div>
        </div>

        <div className="px-2.5 pb-3">
          <button
            onClick={() => {
              setComposeMode('new');
              setComposeReplyTo(null);
              setComposeInitialTo([]);
              setComposeOpen(true);
            }}
            title="写邮件 (C)"
            className={`flex h-9 items-center overflow-hidden rounded-xl bg-brand-600 text-xs font-semibold text-white shadow-sm transition-all duration-300 ease-[cubic-bezier(0.22,1,0.36,1)] hover:bg-brand-700 ${
              sidebarCollapsed ? 'w-10 justify-center px-0' : 'w-full justify-center gap-2 px-3'
            }`}
          >
            <PenSquare className="h-4 w-4 shrink-0" />
            <span className={`whitespace-nowrap transition-opacity duration-150 ${sidebarCollapsed ? 'hidden' : 'opacity-100'}`}>
              写邮件
            </span>
          </button>
        </div>

        <nav
          ref={sidebarNavRef}
          className={`flex-1 space-y-0.5 overflow-x-hidden px-2.5 text-xs ${
            sidebarCollapsed ? 'overflow-y-hidden' : 'overflow-y-auto'
          }`}
        >
          <NavItem
            active={scope === 'unified_inbox'}
            icon={<Inbox className="h-4 w-4" />}
            label="统一收件箱"
            badge={counts.unified_unread}
            collapsed={sidebarCollapsed}
            onClick={() => {
              setScope('unified_inbox');
              setActiveFolderId(null);
            }}
          />
          <NavItem
            active={scope === 'set_aside'}
            icon={<Clock className="h-4 w-4" />}
            label="稍后处理"
            badge={counts.set_aside_count}
            collapsed={sidebarCollapsed}
            onClick={() => {
              setScope('set_aside');
              setActiveFolderId(null);
            }}
          />
          <NavItem
            active={scope === 'starred'}
            icon={<Star className="h-4 w-4" />}
            label="星标邮件"
            badge={counts.starred_count}
            collapsed={sidebarCollapsed}
            onClick={() => {
              setScope('starred');
              setActiveFolderId(null);
            }}
          />
          <NavItem
            active={scope === 'sent'}
            icon={<Send className="h-4 w-4" />}
            label="已发送"
            collapsed={sidebarCollapsed}
            onClick={() => {
              setScope('sent');
              setActiveFolderId(null);
            }}
          />
          <NavItem
            active={scope === 'drafts'}
            icon={<FileEdit className="h-4 w-4" />}
            label="草稿箱"
            badge={counts.drafts_count}
            collapsed={sidebarCollapsed}
            onClick={() => {
              setScope('drafts');
              setActiveFolderId(null);
            }}
          />
          <NavItem
            active={scope === 'trash'}
            icon={<Trash2 className="h-4 w-4" />}
            label="已删除"
            collapsed={sidebarCollapsed}
            onClick={() => {
              setScope('trash');
              setActiveFolderId(null);
              for (const f of folders) {
                if (f.role === 'trash' && f.remote_name !== 'Trash') {
                  syncFolderOnDemand(f.id);
                }
              }
            }}
          />
          <NavItem
            active={scope === 'contacts'}
            icon={<BookUser className="h-4 w-4" />}
            label="联系人"
            collapsed={sidebarCollapsed}
            onClick={() => {
              setScope('contacts');
              setActiveFolderId(null);
            }}
          />

          <div className="my-3 border-t border-slate-200/70 dark:border-slate-800/80" />

          <div className={`w-[196px] transition-opacity duration-200 ${sidebarCollapsed ? 'hidden' : 'opacity-100 delay-100'}`}>
          <div className="flex items-center justify-between whitespace-nowrap px-2 pb-1 text-[11px] font-medium text-slate-400">
            <span>邮箱账号</span>
            <button
              onClick={() => {
                setEditingAccount(null);
                setAccountModalOpen(true);
              }}
              className="rounded p-0.5 hover:bg-black/5 hover:text-brand-600 dark:hover:bg-white/10"
              title="添加邮箱账号"
            >
              <Plus className="h-3.5 w-3.5" />
            </button>
          </div>

          {accounts.map((acc) => {
            const isCollapsed = collapsedAccounts.has(acc.id);
            return (
            <div key={acc.id} className="mb-2">
              <div className="group flex items-center justify-between gap-1 whitespace-nowrap px-1 py-1 text-[11px] font-semibold text-slate-600 dark:text-slate-300">
                <button
                  type="button"
                  onClick={() => toggleAccountCollapse(acc.id)}
                  title={isCollapsed ? `展开 ${acc.email}` : `折叠 ${acc.email}`}
                  className="flex min-w-0 flex-1 items-center gap-1 rounded px-1 py-0.5 text-left transition hover:bg-black/5 dark:hover:bg-white/10"
                >
                  {isCollapsed ? (
                    <ChevronRight className="h-3 w-3 shrink-0 text-slate-400" />
                  ) : (
                    <ChevronDown className="h-3 w-3 shrink-0 text-slate-400" />
                  )}
                  <span
                    className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                      acc.enabled ? 'bg-emerald-500' : 'bg-slate-400'
                    }`}
                  />
                  <span className="truncate">{acc.display_name || acc.email}</span>
                </button>
                <div className="flex shrink-0 items-center gap-0.5">
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      syncAccount(acc);
                    }}
                    disabled={!acc.enabled || syncingAccounts.has(acc.id)}
                    title={`同步 ${acc.email}（同步邮件与远端文件夹）`}
                    className="rounded p-0.5 text-slate-400 transition hover:bg-black/5 hover:text-brand-600 disabled:opacity-50 dark:hover:bg-white/10 dark:hover:text-blue-400"
                  >
                    <RefreshCw
                      className={`h-3 w-3 ${
                        syncingAccounts.has(acc.id) ? 'animate-spin text-brand-600 dark:text-blue-400' : ''
                      }`}
                    />
                  </button>
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      openCreateFolderDialog(acc);
                    }}
                    title={`在 ${acc.email} 中新建自定义文件夹`}
                    className="rounded p-0.5 text-slate-400 transition hover:bg-black/5 hover:text-brand-600 dark:hover:bg-white/10 dark:hover:text-blue-400"
                  >
                    <FolderPlus className="h-3 w-3" />
                  </button>
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      setEditingAccount(acc);
                      setAccountModalOpen(true);
                    }}
                    title={`邮箱设置（仅针对 ${acc.email}）`}
                    className="rounded p-0.5 text-slate-400 transition hover:bg-black/5 hover:text-brand-600 dark:hover:bg-white/10 dark:hover:text-blue-400"
                  >
                    <Settings className="h-3 w-3" />
                  </button>
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      handleRemoveAccount(acc);
                    }}
                    title={`移除账号 ${acc.email}`}
                    className="rounded p-0.5 text-slate-400 opacity-0 transition hover:bg-rose-50 hover:text-rose-600 group-hover:opacity-100 dark:hover:bg-rose-950/40 dark:hover:text-rose-400"
                  >
                    <Trash2 className="h-3 w-3" />
                  </button>
                </div>
              </div>
              {!isCollapsed && (
              <div className="ml-2 space-y-0.5">
                {(foldersByAccount.get(acc.id) ?? []).map((f) => (
                  <div
                    key={f.id}
                    onClick={() => {
                      setScope('folder');
                      setActiveFolderId(f.id);
                      syncFolderOnDemand(f.id);
                    }}
                    onContextMenu={(e) => handleFolderContextMenu(e, f)}
                    role="button"
                    tabIndex={0}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        setScope('folder');
                        setActiveFolderId(f.id);
                        syncFolderOnDemand(f.id);
                      }
                    }}
                    className={`group/folder flex w-full cursor-pointer items-center justify-between gap-1 whitespace-nowrap rounded-lg px-2.5 py-1.5 text-[11px] transition ${
                      scope === 'folder' && activeFolderId === f.id
                        ? 'bg-brand-600/10 font-semibold text-brand-700 dark:bg-brand-500/20 dark:text-blue-300'
                        : 'text-slate-600 hover:bg-black/5 dark:text-slate-400 dark:hover:bg-white/5'
                    }`}
                  >
                    <span className="truncate">{f.display_name}</span>
                    <div className="flex shrink-0 items-center gap-0.5">
                      {!f.role && (
                        <>
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              openRenameFolderDialog(f);
                            }}
                            title={`重命名文件夹「${f.display_name}」`}
                            className="rounded p-0.5 text-slate-400 opacity-0 transition hover:bg-black/10 hover:text-brand-600 group-hover/folder:opacity-100 dark:hover:bg-white/10 dark:hover:text-blue-400"
                          >
                            <Pencil className="h-2.5 w-2.5" />
                          </button>
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              setFolderDeleteDialog(f);
                            }}
                            title={`删除文件夹「${f.display_name}」`}
                            className="rounded p-0.5 text-slate-400 opacity-0 transition hover:bg-rose-50 hover:text-rose-600 group-hover/folder:opacity-100 dark:hover:bg-rose-950/40 dark:hover:text-rose-400"
                          >
                            <Trash2 className="h-2.5 w-2.5" />
                          </button>
                        </>
                      )}
                      {f.unread_count > 0 && (
                        <span className="rounded-full bg-brand-600/15 px-1.5 py-0.5 text-[10px] font-semibold text-brand-700 dark:text-blue-300">
                          {f.unread_count}
                        </span>
                      )}
                    </div>
                  </div>
                ))}
              </div>
              )}
            </div>
            );
          })}
          </div>
        </nav>

        <div className="flex flex-col gap-0.5 overflow-hidden border-t border-slate-200/60 px-2.5 py-2 text-xs dark:border-slate-800/80">
          <button
            onClick={() => {
              setEditingAccount(null);
              setAccountModalOpen(true);
            }}
            title="添加账号"
            className="flex h-9 w-full items-center overflow-hidden rounded-xl text-slate-600 transition hover:bg-black/5 dark:text-slate-300 dark:hover:bg-white/10"
          >
            <span className="flex h-9 w-10 shrink-0 items-center justify-center">
              <Plus className="h-4 w-4" />
            </span>
            <span className={`whitespace-nowrap transition-opacity duration-200 ${sidebarCollapsed ? 'pointer-events-none opacity-0' : 'opacity-100 delay-75'}`}>
              添加账号
            </span>
          </button>
          <button
            onClick={() => setSettingsOpen(true)}
            title="全局设置与性能监控"
            className="flex h-9 w-full items-center overflow-hidden rounded-xl text-slate-600 transition hover:bg-black/5 dark:text-slate-300 dark:hover:bg-white/10"
          >
            <span className="flex h-9 w-10 shrink-0 items-center justify-center">
              <Settings className="h-4 w-4" />
            </span>
            <span className={`whitespace-nowrap transition-opacity duration-200 ${sidebarCollapsed ? 'pointer-events-none opacity-0' : 'opacity-100 delay-75'}`}>
              全局设置
            </span>
          </button>
        </div>
      </aside>
      </div>

      {/* 2 & 3. Contacts View OR Message List + Reading Pane */}
      {scope === 'contacts' ? (
        <main className="canvas-panel relative z-10 min-w-0 flex-1 overflow-hidden rounded-2xl">
          <ContactsView
            contacts={savedContacts}
            onSaveContact={handleSaveContact}
            onDeleteContacts={handleDeleteContacts}
            onComposeTo={handleComposeTo}
            onToast={showToast}
          />
        </main>
      ) : (
      <>
      {/* 2. Middle Solid Canvas Message List (Pure White / Pure Dark) */}
      <section className="canvas-panel relative z-10 flex w-[348px] shrink-0 flex-col overflow-hidden rounded-2xl">
        <div className="space-y-2 border-b border-slate-200/70 px-3.5 py-3 dark:border-white/[0.06]">
          <div className="relative">
            <Search className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-slate-400" />
            <input
              ref={searchInputRef}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="本地秒搜邮件 (Ctrl+K)"
              className="w-full rounded-xl border border-slate-200/80 bg-slate-100/80 py-1.5 pl-8 pr-3 text-xs outline-none placeholder:text-slate-400 focus:border-slate-400 focus:bg-white dark:border-white/10 dark:bg-white/[0.06] dark:text-slate-100 dark:focus:bg-white/[0.1]"
            />
          </div>

          {scope === 'trash' && !trashSelectMode && (
            <div className="flex items-center justify-between gap-2 rounded-xl bg-rose-50/70 px-2.5 py-2 text-[11px] dark:bg-rose-950/30">
              <span className="text-rose-700 dark:text-rose-200">
                删除时可选择同步远端或仅本地
              </span>
              {messages.length > 0 && (
                <div className="flex shrink-0 items-center gap-1.5">
                  <button
                    onClick={() => {
                      setTrashSelectMode(true);
                      setSelectedTrashIds(new Set());
                    }}
                    className="rounded-md border border-rose-200 bg-white px-2 py-0.5 text-[11px] font-medium text-rose-700 transition hover:bg-rose-50 dark:border-rose-800 dark:bg-slate-900 dark:text-rose-200"
                  >
                    多选
                  </button>
                  <button
                    onClick={handleEmptyTrash}
                    className="rounded-md bg-rose-600 px-2 py-0.5 text-[11px] font-medium text-white transition hover:bg-rose-700"
                    title="彻底清空已删除邮件"
                  >
                    清空
                  </button>
                </div>
              )}
            </div>
          )}

          {trashSelectMode && scope !== 'drafts' && (
            <div className="space-y-1.5 rounded-xl border border-blue-200/80 bg-blue-50/80 px-2.5 py-2 text-[11px] dark:border-blue-500/30 dark:bg-blue-950/50">
              <div className="flex items-center justify-between gap-2">
                <label className="flex cursor-pointer items-center gap-1.5 font-medium text-blue-800 dark:text-blue-200">
                  <input
                    type="checkbox"
                    checked={messages.length > 0 && selectedTrashIds.size === messages.length}
                    onChange={toggleSelectAllTrash}
                    className="h-3.5 w-3.5 accent-brand-600"
                  />
                  <span>已选 {selectedTrashIds.size} 封</span>
                </label>
                <button
                  onClick={() => {
                    setTrashSelectMode(false);
                    setSelectedTrashIds(new Set());
                  }}
                  className="rounded-md px-2 py-0.5 text-[11px] text-slate-500 hover:bg-black/5 dark:text-slate-300 dark:hover:bg-white/10"
                >
                  取消
                </button>
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                <button
                  onClick={() => handleBatchMarkRead(Array.from(selectedTrashIds), true, true)}
                  disabled={selectedTrashIds.size === 0}
                  className="inline-flex items-center gap-1 rounded-md bg-brand-600 px-2 py-1 text-[11px] font-medium text-white transition hover:bg-brand-700 disabled:opacity-40"
                >
                  <MailOpen className="h-3 w-3" />
                  标为已读
                </button>
                <button
                  onClick={() => handleBatchMarkRead(Array.from(selectedTrashIds), false, true)}
                  disabled={selectedTrashIds.size === 0}
                  className="inline-flex items-center gap-1 rounded-md border border-blue-300/80 bg-white px-2 py-1 text-[11px] font-medium text-blue-700 transition hover:bg-blue-50 disabled:opacity-40 dark:border-blue-500/40 dark:bg-slate-900 dark:text-blue-200"
                >
                  <Mail className="h-3 w-3" />
                  标为未读
                </button>
                {scope === 'trash' && (
                  <button
                    onClick={() =>
                      requestTrashDelete(
                        Array.from(selectedTrashIds),
                        `选中的 ${selectedTrashIds.size} 封邮件`,
                        true
                      )
                    }
                    disabled={selectedTrashIds.size === 0}
                    className="inline-flex items-center gap-1 rounded-md bg-rose-600 px-2 py-1 text-[11px] font-medium text-white transition hover:bg-rose-700 disabled:opacity-40"
                  >
                    <Trash2 className="h-3 w-3" />
                    删除所选
                  </button>
                )}
              </div>
            </div>
          )}

          {scope === 'drafts' && (
            <div className="flex items-center justify-between gap-2 rounded-xl bg-blue-50/70 px-2.5 py-1.5 text-[11px] dark:bg-blue-950/30">
              <span className="text-blue-800 dark:text-blue-200">
                可在写邮件时选择是否同步草稿到远端
              </span>
              <span className="shrink-0 text-[10px] text-slate-500 dark:text-slate-400">
                {drafts.length} 份
              </span>
            </div>
          )}

          <div className="flex items-center justify-between text-[11px]">
            <div className="flex gap-1">
              {(
                [
                  ['all', '全部'],
                  ['unread', '未读'],
                  ['attachments', '附件'],
                ] as const
              ).map(([k, label]) => (
                <button
                  key={k}
                  onClick={() => setFilter(k)}
                  className={`rounded-md px-2 py-0.5 font-medium transition ${
                    filter === k
                      ? 'bg-slate-900 text-white dark:bg-white dark:text-slate-900'
                      : 'text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800'
                  }`}
                >
                  {label}
                </button>
              ))}
            </div>
            <div className="flex items-center gap-1">
              {scope !== 'drafts' && (
                <button
                  onClick={() => {
                    setTrashSelectMode((v) => !v);
                    setSelectedTrashIds(new Set());
                  }}
                  title={trashSelectMode ? '退出多选' : '多选邮件（批量标为已读/未读或删除）'}
                  className={`rounded p-1 transition ${
                    trashSelectMode
                      ? 'bg-blue-100 text-blue-700 dark:bg-blue-500/25 dark:text-blue-300'
                      : 'text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800'
                  }`}
                >
                  <CheckSquare className="h-3.5 w-3.5" />
                </button>
              )}
              <button
                onClick={toggleGroupByCorrespondent}
                title={
                  groupByCorrespondent
                    ? '当前：已合并相同发件人/收件人（点击取消）'
                    : '合并相同发件人/收件人'
                }
                className={`rounded p-1 transition ${
                  groupByCorrespondent
                    ? 'bg-brand-600/15 text-brand-600 dark:bg-brand-500/25 dark:text-blue-300'
                    : 'text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800'
                }`}
              >
                <Users className="h-3.5 w-3.5" />
              </button>
              <button
                onClick={toggleViewMode}
                title={threaded ? '当前：会话聚合（点击切换单封）' : '当前：单封平铺（点击切换会话）'}
                className="rounded p-1 text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800"
              >
                <Layers className={`h-3.5 w-3.5 ${threaded ? 'text-brand-600' : ''}`} />
              </button>
              <button
                onClick={toggleDensity}
                title={compact ? '当前：紧凑视图' : '当前：舒适视图'}
                className="rounded p-1 text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800"
              >
                <List className={`h-3.5 w-3.5 ${compact ? 'text-brand-600' : ''}`} />
              </button>
            </div>
          </div>
        </div>

        <div
          ref={listParentRef}
          onWheel={handleListWheel}
          className="relative flex-1 overflow-y-auto"
        >
          {(pullSyncHint || (syncing && scope !== 'drafts')) && (
            <div className="sticky top-0 z-20 flex items-center justify-center gap-1.5 border-b border-blue-200/80 bg-blue-50 py-1.5 text-[11px] font-semibold text-blue-700 dark:border-blue-500/30 dark:bg-blue-950/90 dark:text-blue-200">
              <RefreshCw className={`h-3.5 w-3.5 ${syncing ? 'animate-spin' : ''}`} />
              <span>{syncing ? '正在同步最新邮件…' : '继续向上滚动以同步邮件'}</span>
            </div>
          )}
          {scope === 'drafts' ? (
            drafts.length === 0 ? (
              <div className="flex h-full flex-col items-center justify-center gap-2 text-xs text-slate-400">
                <FileEdit className="h-6 w-6 opacity-50" />
                <span>草稿箱为空</span>
              </div>
            ) : (
              <div className="divide-y divide-slate-100 dark:divide-white/[0.05]">
                {drafts.map((d) => (
                  <div
                    key={d.id}
                    className="group flex items-start justify-between gap-2 px-3.5 py-3 hover:bg-slate-50 dark:hover:bg-white/[0.04]"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center justify-between gap-2">
                        <span className="truncate text-xs font-semibold text-slate-800 dark:text-slate-100">
                          {d.subject || '(无主题草稿)'}
                        </span>
                        <span className="shrink-0 text-[10px] text-slate-400">
                          {formatRelativeTime(d.updated_at)}
                        </span>
                      </div>
                      <div className="mt-0.5 truncate text-[11px] text-slate-500 dark:text-slate-400">
                        {d.text_body || '(空内容)'}
                      </div>
                    </div>
                    <button
                      onClick={() => handleDeleteDraft(d.id)}
                      title="删除草稿"
                      className="rounded p-1 text-slate-400 opacity-0 transition hover:bg-rose-50 hover:text-rose-600 group-hover:opacity-100 dark:hover:bg-rose-950/40"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                ))}
              </div>
            )
          ) : messages.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-2 text-xs text-slate-400">
              <FileEdit className="h-6 w-6 opacity-50" />
              <span>当前视图暂无邮件</span>
            </div>
          ) : (
            <div
              style={{
                height: `${rowVirtualizer.getTotalSize()}px`,
                width: '100%',
                position: 'relative',
              }}
            >
              {rowVirtualizer.getVirtualItems().map((vRow) => {
                const msg = displayedMessages[vRow.index];
                if (!msg) return null;
                const selected = msg.id === selectedId;
                const trashChecked = selectedTrashIds.has(msg.id);
                return (
                  <button
                    key={msg.id}
                    onClick={() => {
                      if (trashSelectMode) {
                        toggleTrashSelect(msg.id);
                      } else {
                        if (msg.id === selectedId && lastAutoReadIdRef.current === msg.id) {
                          lastAutoReadIdRef.current = null;
                          setReadRetryTick((t) => t + 1);
                        } else {
                          setSelectedId(msg.id);
                        }
                      }
                    }}
                    onContextMenu={(e) => handleRowContextMenu(e, msg)}
                    style={{
                      position: 'absolute',
                      top: 0,
                      left: 0,
                      width: '100%',
                      height: `${vRow.size}px`,
                      transform: `translateY(${vRow.start}px)`,
                    }}
                    className={`group relative flex items-center gap-3 border-b border-slate-100 px-3.5 text-left transition dark:border-white/[0.05] ${
                      selected
                        ? 'row-selected'
                        : trashChecked && trashSelectMode
                          ? 'bg-blue-50/80 dark:bg-blue-950/35'
                          : !msg.is_read
                            ? 'bg-blue-50/70 hover:bg-blue-100/70 dark:bg-blue-500/[0.11] dark:hover:bg-blue-500/[0.17]'
                            : 'hover:bg-slate-50 dark:hover:bg-white/[0.04]'
                    }`}
                  >
                    {!msg.is_read && !trashSelectMode && (
                      <span className="absolute left-0.5 top-2.5 bottom-2.5 w-[4px] rounded-full bg-blue-600 dark:bg-blue-400" />
                    )}
                    {trashSelectMode ? (
                      <input
                        type="checkbox"
                        checked={trashChecked}
                        onChange={() => toggleTrashSelect(msg.id)}
                        onClick={(e) => e.stopPropagation()}
                        className="h-4 w-4 shrink-0 accent-brand-600"
                      />
                    ) : (
                      <div className="relative shrink-0">
                        <div
                          className="flex h-8 w-8 items-center justify-center rounded-full text-xs font-semibold text-white shadow-sm"
                          style={{
                            backgroundColor: avatarColor(
                              isSentView
                                ? msg.to_display || msg.from_addr || msg.from_name
                                : msg.from_addr || msg.from_name
                            ),
                          }}
                        >
                          {(
                            (isSentView
                              ? msg.to_display || msg.from_name || msg.from_addr
                              : msg.from_name || msg.from_addr) || '?'
                          )[0].toUpperCase()}
                        </div>
                        {!msg.is_read && (
                          <span className="absolute -right-0.5 -top-0.5 h-2.5 w-2.5 rounded-full bg-blue-600 ring-2 ring-white dark:bg-blue-400 dark:ring-[#121214]" />
                        )}
                      </div>
                    )}
                    <div className="min-w-0 flex-1">
                    <div className="flex w-full items-center justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-1.5">
                        {!msg.is_read && (() => {
                          const groupUnread = effectiveGrouping
                            ? correspondentUnreadCounts.get(msg.id) ?? 1
                            : 1;
                          return (
                            <span
                              role="button"
                              tabIndex={0}
                              title={
                                effectiveGrouping && groupUnread > 1
                                  ? `组内还有 ${groupUnread} 封未读，点击全部标为已读`
                                  : '点击标为已读'
                              }
                              onClick={async (e) => {
                                e.stopPropagation();
                                const allIds = await resolveAllMemberIds(msg);
                                await handleBatchMarkRead(allIds, true);
                              }}
                              className="shrink-0 cursor-pointer rounded-full bg-blue-600 px-1.5 py-[1px] text-[9px] font-bold leading-tight text-white transition hover:bg-blue-700 dark:bg-blue-500 dark:hover:bg-blue-400"
                            >
                              {groupUnread > 1 ? `未读 ${groupUnread}` : '未读'}
                            </span>
                          );
                        })()}
                        <span
                          className={`truncate text-xs ${
                            !msg.is_read
                              ? 'font-bold text-slate-950 dark:text-white'
                              : 'font-medium text-slate-700 dark:text-slate-200'
                          }`}
                        >
                          {isSentView
                            ? `收件人：${msg.to_display || msg.from_name || msg.from_addr}`
                            : msg.from_name || msg.from_addr}
                        </span>
                        {msg.thread_count > 1 && (
                          <span className="rounded bg-slate-200/80 px-1 text-[10px] font-medium text-slate-600 dark:bg-white/10 dark:text-slate-300">
                            {msg.thread_count}
                          </span>
                        )}
                      </div>
                      <span
                        className={`shrink-0 text-[10px] ${
                          !msg.is_read
                            ? 'font-semibold text-blue-600 dark:text-blue-300'
                            : 'text-slate-400 dark:text-slate-500'
                        }`}
                      >
                        {formatRelativeTime(msg.sent_at)}
                      </span>
                    </div>

                    <div className="mt-0.5 flex w-full items-center gap-1.5">
                      <span
                        className={`truncate text-xs ${
                          !msg.is_read
                            ? 'font-bold text-slate-900 dark:text-white'
                            : 'text-slate-600 dark:text-slate-300'
                        }`}
                      >
                        {msg.subject || '(无主题)'}
                      </span>
                      {msg.otp_code && (
                        <span className="shrink-0 rounded bg-brand-100 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-brand-700 dark:bg-brand-500/20 dark:text-blue-300">
                          {msg.otp_code}
                        </span>
                      )}
                      {msg.has_attachments && (
                        <Paperclip className="h-3 w-3 shrink-0 text-slate-400" />
                      )}
                      {msg.is_set_aside && (
                        <Clock className="h-3 w-3 shrink-0 text-amber-500" />
                      )}
                      {msg.is_starred && (
                        <Star className="h-3 w-3 shrink-0 fill-amber-400 text-amber-400" />
                      )}
                    </div>

                    {!compact && (
                      <div
                        className={`mt-0.5 truncate text-[11px] ${
                          !msg.is_read
                            ? 'text-slate-700 dark:text-slate-300'
                            : 'text-slate-500 dark:text-slate-400'
                        }`}
                      >
                        {msg.snippet}
                      </div>
                    )}
                    </div>
                    {!trashSelectMode && (
                      <div className="flex shrink-0 items-center gap-0.5 opacity-0 transition group-hover:opacity-100">
                        <span
                          role="button"
                          tabIndex={0}
                          title={msg.is_read ? '标为未读' : '标为已读'}
                          onClick={async (e) => {
                            e.stopPropagation();
                            const allIds = await resolveAllMemberIds(msg);
                            await handleBatchMarkRead(allIds, !msg.is_read);
                          }}
                          onKeyDown={(e) => {
                            if (e.key === 'Enter' || e.key === ' ') {
                              e.preventDefault();
                              e.stopPropagation();
                              handleBatchMarkRead([msg.id], !msg.is_read);
                            }
                          }}
                          className="rounded-lg p-1.5 text-slate-400 transition hover:bg-blue-100 hover:text-blue-600 dark:hover:bg-blue-500/20 dark:hover:text-blue-300"
                        >
                          {msg.is_read ? (
                            <Mail className="h-3.5 w-3.5" />
                          ) : (
                            <MailOpen className="h-3.5 w-3.5" />
                          )}
                        </span>
                        {scope === 'trash' && (
                          <span
                            role="button"
                            tabIndex={0}
                            title="彻底删除此邮件"
                            onClick={(e) => {
                              e.stopPropagation();
                              requestTrashDelete([msg.id], `「${msg.subject || '(无主题)'}」`);
                            }}
                            onKeyDown={(e) => {
                              if (e.key === 'Enter' || e.key === ' ') {
                                e.preventDefault();
                                e.stopPropagation();
                                requestTrashDelete([msg.id], `「${msg.subject || '(无主题)'}」`);
                              }
                            }}
                            className="rounded-lg p-1.5 text-slate-400 transition hover:bg-rose-50 hover:text-rose-600 dark:hover:bg-rose-950/40 dark:hover:text-rose-400"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </span>
                        )}
                      </div>
                    )}
                  </button>
                );
              })}
            </div>
          )}
        </div>
      </section>

      {/* 3. Right Solid Canvas Reading Pane */}
      <main className="canvas-panel relative z-10 min-w-0 flex-1 overflow-hidden rounded-2xl">
        <MessageView
          messages={threadDetails}
          isDark={isDark}
          isTrashView={scope === 'trash'}
          onToggleRead={(ids, isRead) => handleBatchMarkRead(ids, isRead)}
          onOpenContextMenu={openCustomContextMenu}
          onRequestTrashDelete={(ids, label) => requestTrashDelete(ids, label)}
          onReply={(msg, mode) => {
            setComposeMode(mode);
            setComposeReplyTo(msg);
            setComposeInitialTo([]);
            setComposeOpen(true);
          }}
          onRefresh={refreshMetaAndList}
          onToast={showToast}
        />
      </main>
      </>
      )}
      </div>

      {/* Modals */}
      <ComposeModal
        open={composeOpen}
        accounts={accounts}
        replyTo={composeReplyTo}
        mode={composeMode}
        initialTo={composeInitialTo}
        savedContacts={savedContacts}
        onSaveContact={(email, note) => handleSaveContact(email, note)}
        onDeleteContact={(email) => handleDeleteContacts([email])}
        syncDraftsRemote={config?.sync_drafts_remote ?? false}
        onToggleSyncDraftsRemote={updateSyncDraftsRemote}
        onClose={() => setComposeOpen(false)}
        onEnqueued={(outboxId, undoSecs) => {
          if (undoSecs > 0) {
            setUndoBanner({ outboxId, left: undoSecs });
          } else {
            showToast('邮件已加入发送队列');
          }
          refreshMetaAndList();
        }}
        onToast={showToast}
      />

      <AccountModal
        open={accountModalOpen}
        providers={providers}
        editingAccount={editingAccount}
        onClose={() => {
          setAccountModalOpen(false);
          setEditingAccount(null);
        }}
        onAdded={refreshMetaAndList}
        onToast={showToast}
      />

      {config && (
        <SettingsModal
          open={settingsOpen}
          config={config}
          accounts={accounts}
          onEditAccount={(acc) => {
            setSettingsOpen(false);
            setEditingAccount(acc);
            setAccountModalOpen(true);
          }}
          onRemoveAccount={handleRemoveAccount}
          dataDir={dataDir}
          portable={portable}
          glassStyle={glassStyle}
          onGlassStyleChange={setGlassStyle}
          glassIntensity={glassIntensity}
          onGlassIntensityChange={setGlassIntensity}
          floatingRail={floatingRail}
          onFloatingRailChange={setFloatingRail}
          autoMarkReadSecs={autoMarkReadSecs}
          onAutoMarkReadSecsChange={setAutoMarkReadSecs}
          onClose={() => setSettingsOpen(false)}
          onConfigSaved={setConfig}
          onThemePreview={(theme) => setConfig((prev) => (prev ? { ...prev, theme } : prev))}
          onToast={showToast}
        />
      )}

      {/* Trash permanent delete confirmation dialog */}
      {trashDeleteDialog && (
        <div className="fixed inset-0 z-[70] flex items-center justify-center bg-slate-900/45 p-4 backdrop-blur-sm">
          <div className="w-full max-w-sm overflow-hidden rounded-2xl glass-modal p-5">
            <div className="flex items-start gap-3">
              <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-rose-100 text-rose-600 dark:bg-rose-950/60 dark:text-rose-400">
                <Trash2 className="h-4.5 w-4.5" />
              </div>
              <div className="min-w-0 flex-1">
                <h3 className="text-sm font-semibold text-slate-900 dark:text-slate-100">
                  选择删除方式
                </h3>
                <p className="mt-1 break-words text-xs leading-relaxed text-slate-500 dark:text-slate-400">
                  即将彻底删除 {trashDeleteDialog.label}。请选择是否同时删除远端邮箱服务器上的邮件，删除后无法撤销。
                </p>
              </div>
            </div>
            <div className="mt-4 flex flex-col gap-2">
              <button
                onClick={() => handleConfirmTrashDelete(true)}
                className="w-full rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white transition hover:bg-rose-700"
              >
                同时删除远端
              </button>
              <button
                onClick={() => handleConfirmTrashDelete(false)}
                className="w-full rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-medium text-slate-700 transition hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
              >
                仅删除本地
              </button>
              <button
                onClick={() => setTrashDeleteDialog(null)}
                className="w-full rounded-xl px-3.5 py-1.5 text-xs text-slate-500 transition hover:bg-slate-100 dark:text-slate-400 dark:hover:bg-slate-800"
              >
                取消
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Create / Rename custom folder dialog */}
      {folderDialog && (
        <div
          className="fixed inset-0 z-[70] flex items-center justify-center bg-slate-900/45 p-4 backdrop-blur-sm"
          onClick={() => {
            if (!folderDialogBusy) setFolderDialog(null);
          }}
        >
          <div
            className="w-full max-w-sm overflow-hidden rounded-2xl glass-modal p-5"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-start gap-3">
              <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-brand-600/10 text-brand-600 dark:bg-brand-500/20 dark:text-blue-400">
                {folderDialog.mode === 'create' ? (
                  <FolderPlus className="h-4.5 w-4.5" />
                ) : (
                  <Pencil className="h-4.5 w-4.5" />
                )}
              </div>
              <div className="min-w-0 flex-1">
                <h3 className="text-sm font-semibold text-slate-900 dark:text-slate-100">
                  {folderDialog.mode === 'create' ? '新建自定义文件夹' : '重命名自定义文件夹'}
                </h3>
                <p className="mt-1 break-words text-xs leading-relaxed text-slate-500 dark:text-slate-400">
                  {folderDialog.mode === 'create'
                    ? `将在「${folderDialog.accountLabel}」中创建并同步到远端邮箱。`
                    : `将「${folderDialog.folder.display_name}」重命名并同步到远端邮箱。`}
                </p>
              </div>
            </div>
            <input
              type="text"
              autoFocus
              value={folderNameInput}
              disabled={folderDialogBusy}
              maxLength={64}
              placeholder="输入文件夹名称（不支持 / 或 \\）"
              onChange={(e) => setFolderNameInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  handleSubmitFolderDialog();
                } else if (e.key === 'Escape' && !folderDialogBusy) {
                  setFolderDialog(null);
                }
              }}
              className="mt-3.5 w-full rounded-xl border border-slate-200 bg-white/90 px-3 py-2 text-xs text-slate-900 outline-none transition focus:border-brand-500 focus:ring-2 focus:ring-brand-500/20 dark:border-slate-700 dark:bg-slate-800/90 dark:text-slate-100"
            />
            <div className="mt-4 flex justify-end gap-2">
              <button
                type="button"
                disabled={folderDialogBusy}
                onClick={() => setFolderDialog(null)}
                className="rounded-xl px-3.5 py-1.5 text-xs text-slate-500 transition hover:bg-slate-100 disabled:opacity-50 dark:text-slate-400 dark:hover:bg-slate-800"
              >
                取消
              </button>
              <button
                type="button"
                disabled={folderDialogBusy || !folderNameInput.trim()}
                onClick={handleSubmitFolderDialog}
                className="inline-flex items-center gap-1.5 rounded-xl bg-brand-600 px-3.5 py-1.5 text-xs font-semibold text-white transition hover:bg-brand-700 disabled:opacity-50"
              >
                {folderDialogBusy && <RefreshCw className="h-3 w-3 animate-spin" />}
                {folderDialog.mode === 'create' ? '创建并同步' : '保存并同步'}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Delete custom folder confirmation dialog */}
      {folderDeleteDialog && (
        <div
          className="fixed inset-0 z-[70] flex items-center justify-center bg-slate-900/45 p-4 backdrop-blur-sm"
          onClick={() => {
            if (!folderDeleteBusy) setFolderDeleteDialog(null);
          }}
        >
          <div
            className="w-full max-w-sm overflow-hidden rounded-2xl glass-modal p-5"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-start gap-3">
              <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-rose-100 text-rose-600 dark:bg-rose-950/60 dark:text-rose-400">
                <Trash2 className="h-4.5 w-4.5" />
              </div>
              <div className="min-w-0 flex-1">
                <h3 className="text-sm font-semibold text-slate-900 dark:text-slate-100">
                  删除自定义文件夹
                </h3>
                <p className="mt-1 break-words text-xs leading-relaxed text-slate-500 dark:text-slate-400">
                  确定要删除「{folderDeleteDialog.display_name}」吗？该操作会同步删除远端邮箱中的此文件夹（部分邮箱要求文件夹为空或会一并删除其中邮件），删除后无法撤销。
                </p>
              </div>
            </div>
            <div className="mt-4 flex justify-end gap-2">
              <button
                type="button"
                disabled={folderDeleteBusy}
                onClick={() => setFolderDeleteDialog(null)}
                className="rounded-xl px-3.5 py-1.5 text-xs text-slate-500 transition hover:bg-slate-100 disabled:opacity-50 dark:text-slate-400 dark:hover:bg-slate-800"
              >
                取消
              </button>
              <button
                type="button"
                disabled={folderDeleteBusy}
                onClick={handleConfirmFolderDelete}
                className="inline-flex items-center gap-1.5 rounded-xl bg-rose-600 px-3.5 py-1.5 text-xs font-semibold text-white transition hover:bg-rose-700 disabled:opacity-50"
              >
                {folderDeleteBusy && <RefreshCw className="h-3 w-3 animate-spin" />}
                确认删除并同步远端
              </button>
            </div>
          </div>
        </div>
      )}

      <ContextMenu menu={contextMenu} onClose={() => setContextMenu(null)} />

      {/* Undo-send bar */}
      {undoBanner && (
        <div className="glass-pill fixed bottom-5 left-1/2 z-50 flex -translate-x-1/2 items-center gap-3 rounded-2xl px-4 py-2.5 text-xs text-slate-900 dark:text-white">
          <span>正在发送（{undoBanner.left} 秒后正式发出）</span>
          <button
            onClick={handleUndoSend}
            className="inline-flex items-center gap-1 rounded-md bg-brand-600 px-2.5 py-1 font-semibold text-white hover:bg-brand-500"
          >
            <Undo2 className="h-3.5 w-3.5" />
            撤销发送
          </button>
        </div>
      )}

      {/* Theme-aware stacked Toast notifications centered in the app window */}
      {toasts.length > 0 && (
        <div
          className={`pointer-events-none fixed left-1/2 z-[60] flex max-w-md -translate-x-1/2 flex-col items-center gap-2 ${
            undoBanner ? 'bottom-16' : 'bottom-6'
          }`}
        >
          {toasts.map((item) => {
            const accent =
              item.kind === 'success'
                ? 'border-l-emerald-500 text-emerald-600 dark:text-emerald-400'
                : item.kind === 'error'
                  ? 'border-l-rose-500 text-rose-600 dark:text-rose-400'
                  : item.kind === 'warning'
                    ? 'border-l-amber-500 text-amber-600 dark:text-amber-400'
                    : 'border-l-brand-500 text-brand-600 dark:text-blue-400';
            const Icon =
              item.kind === 'success'
                ? CheckCircle2
                : item.kind === 'error'
                  ? AlertCircle
                  : item.kind === 'warning'
                    ? AlertTriangle
                    : Info;
            return (
              <div
                key={item.id}
                className={`glass-pill toast-enter pointer-events-auto flex items-start gap-2.5 rounded-xl border-l-4 px-3.5 py-2.5 text-xs ${accent}`}
              >
                <Icon className="mt-0.5 h-4 w-4 shrink-0" />
                <span className="max-w-[260px] break-words leading-relaxed text-slate-800 dark:text-slate-100">
                  {item.text}
                </span>
                <button
                  onClick={() => dismissToast(item.id)}
                  className="ml-1 rounded p-0.5 text-slate-400 hover:bg-black/5 hover:text-slate-600 dark:hover:bg-white/10 dark:hover:text-slate-200"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

const AVATAR_PALETTE = [
  '#22c55e', '#3b82f6', '#8b5cf6', '#ec4899',
  '#f59e0b', '#06b6d4', '#14b8a6', '#ef4444',
];

function decodeImapUtf7(input: string): string {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,';
  return input.replace(/&([^-]*)-/g, (full, encoded: string) => {
    if (encoded === '') return '&';
    let acc = 0;
    let bits = 0;
    const bytes: number[] = [];
    for (let i = 0; i < encoded.length; i++) {
      const v = alphabet.indexOf(encoded[i]);
      if (v === -1) return full;
      acc = (acc << 6) | v;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        bytes.push((acc >> bits) & 0xff);
      }
    }
    if (bytes.length < 2 || bytes.length % 2 !== 0) return full;
    let out = '';
    for (let i = 0; i < bytes.length; i += 2) {
      out += String.fromCharCode((bytes[i] << 8) | bytes[i + 1]);
    }
    return out;
  });
}

function avatarColor(seed: string): string {
  let h = 0;
  for (let i = 0; i < seed.length; i++) {
    h = (h * 31 + seed.charCodeAt(i)) | 0;
  }
  return AVATAR_PALETTE[Math.abs(h) % AVATAR_PALETTE.length];
}

const NavItem: React.FC<{
  active: boolean;
  icon: React.ReactNode;
  label: string;
  badge?: number;
  collapsed?: boolean;
  onClick: () => void;
}> = ({ active, icon, label, badge, collapsed = false, onClick }) => (
  <button
    onClick={onClick}
    title={badge && badge > 0 ? `${label} (${badge})` : label}
    className={`relative flex h-10 items-center overflow-hidden rounded-xl transition-colors duration-200 ${
      collapsed ? 'mx-auto w-10 justify-center' : 'w-full justify-between'
    } ${
      active
        ? 'nav-active-pill font-semibold'
        : 'text-slate-700 hover:bg-black/[0.05] dark:text-slate-300 dark:hover:bg-white/[0.07]'
    }`}
  >
    <span className={`flex min-w-0 items-center ${collapsed ? 'justify-center' : ''}`}>
      <span className="relative flex h-10 w-10 shrink-0 items-center justify-center">
        {icon}
        {collapsed && typeof badge === 'number' && badge > 0 && (
          <span className="absolute right-1 top-1 flex h-4 min-w-4 items-center justify-center rounded-full bg-rose-500 px-1 text-[9px] font-bold leading-none text-white shadow-sm ring-2 ring-white/80 dark:ring-[#221f28]">
            {badge > 99 ? '99+' : badge}
          </span>
        )}
      </span>
      {!collapsed && (
        <span className="whitespace-nowrap pr-2 transition-opacity duration-200">
          {label}
        </span>
      )}
    </span>
    {!collapsed && typeof badge === 'number' && badge > 0 && (
      <span
        className={`mr-2.5 shrink-0 rounded-full px-1.5 py-0.5 text-[10px] font-semibold transition-opacity duration-200 ${
          active
            ? 'bg-white/20 text-current dark:bg-black/15'
            : 'bg-black/[0.08] text-slate-700 dark:bg-white/15 dark:text-slate-200'
        }`}
      >
        {badge}
      </span>
    )}
  </button>
);
