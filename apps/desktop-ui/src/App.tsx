import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import {
  Clock,
  FileEdit,
  Inbox,
  Layers,
  List,
  Minus,
  PanelLeftClose,
  PanelLeftOpen,
  Paperclip,
  PenSquare,
  Plus,
  RefreshCw,
  Search,
  Send,
  Settings,
  Square,
  Star,
  Trash2,
  Undo2,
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

type NavScope = 'unified_inbox' | 'set_aside' | 'starred' | 'sent' | 'trash' | 'folder';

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
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [threadDetails, setThreadDetails] = useState<MessageDetail[]>([]);
  const [syncing, setSyncing] = useState(false);

  const [composeOpen, setComposeOpen] = useState(false);
  const [composeReplyTo, setComposeReplyTo] = useState<MessageDetail | null>(null);
  const [composeMode, setComposeMode] = useState<'new' | 'reply' | 'replyAll' | 'forward'>('new');
  const [accountModalOpen, setAccountModalOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);

  const [toast, setToast] = useState<string | null>(null);
  const [undoBanner, setUndoBanner] = useState<{ outboxId: string; left: number } | null>(null);

  const searchInputRef = useRef<HTMLInputElement>(null);
  const listParentRef = useRef<HTMLDivElement>(null);

  const showToast = useCallback((text: string) => {
    setToast(text);
    setTimeout(() => setToast((curr) => (curr === text ? null : curr)), 2600);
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

  const [isDark, setIsDark] = useState(false);

  useEffect(() => {
    localStorage.setItem('seeyoumail.floatingRail', String(floatingRail));
  }, [floatingRail]);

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

  const refreshMetaAndList = useCallback(async () => {
    const [accs, fls, cnt] = await Promise.all([
      listAccounts(),
      listFolders(),
      getSidebarCounts(),
    ]);
    setAccounts(accs);
    setFolders(fls);
    setCounts(cnt);

    const trimmed = searchQuery.trim();
    const list = trimmed
      ? await searchMessages(trimmed)
      : await queryMessages({
          scope,
          folderId: activeFolderId,
          filter,
          threaded,
        });
    setMessages(list);
  }, [scope, activeFolderId, filter, threaded, searchQuery]);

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

  // Load selected message or thread conversation
  useEffect(() => {
    if (!selectedId) {
      setThreadDetails([]);
      return;
    }
    let cancelled = false;
    (async () => {
      const item = messages.find((m) => m.id === selectedId);
      if (threaded && item && item.thread_count > 1) {
        const list = await getThreadMessages(item.thread_key);
        if (!cancelled) setThreadDetails(list);
      } else {
        const detail = await getMessageDetail(selectedId);
        if (!cancelled) setThreadDetails(detail ? [detail] : []);
      }
      if (item && !item.is_read) {
        daemonCall('message.mark_read', { message_ids: [item.id], value: true }).catch(() => {});
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [selectedId, messages, threaded]);

  // Subscribe to daemon real-time events
  useEffect(() => {
    let unlistenDaemon: (() => void) | undefined;
    let unlistenFlush: (() => void) | undefined;

    subscribeDaemonEvents((event, payload) => {
      if (event === 'event.db_changed' || event === 'event.new_mail') {
        refreshMetaAndList();
      } else if (event === 'event.sync_progress') {
        setSyncing(payload.phase !== 'idle' && payload.phase !== 'error');
      } else if (event === 'event.otp_detected') {
        showToast(`检测到验证码：${String(payload.code ?? '')}`);
      } else if (event === 'event.window_command') {
        if (payload.compose) {
          setComposeMode('new');
          setComposeReplyTo(null);
          setComposeOpen(true);
        }
        if (typeof payload.open_message_id === 'string') {
          setSelectedId(payload.open_message_id);
        }
      }
    }).then((fn) => (unlistenDaemon = fn));

    subscribeFlushEvent(() => {
      // Save any active state silently before delayed exit
    }).then((fn) => (unlistenFlush = fn));

    return () => {
      unlistenDaemon?.();
      unlistenFlush?.();
    };
  }, [refreshMetaAndList, showToast]);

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
    count: messages.length,
    getScrollElement: () => listParentRef.current,
    estimateSize: () => (compact ? 64 : 88),
    overscan: 8,
  });

  const foldersByAccount = useMemo(() => {
    const map = new Map<string, FolderRow[]>();
    for (const f of folders) {
      const arr = map.get(f.account_id) ?? [];
      arr.push(f);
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

  const toggleDensity = async () => {
    if (!config) return;
    const next: AppConfig = {
      ...config,
      density: config.density === 'comfortable' ? 'compact' : 'comfortable',
    };
    setConfig(next);
    daemonCall('config.update', next).catch(() => {});
  };

  const handleEmptyTrash = async () => {
    if (messages.length === 0) return;
    const ok = window.confirm(`确定要彻底清空「已删除」中的 ${messages.length} 封邮件吗？此操作无法撤销。`);
    if (!ok) return;
    try {
      await daemonCall('message.delete', {
        message_ids: messages.map((m) => m.id),
        permanent: true,
      });
      setSelectedId(null);
      setThreadDetails([]);
      showToast('已清空「已删除」邮件');
      refreshMetaAndList();
    } catch (e) {
      showToast(`清空失败：${String(e)}`);
    }
  };

  const triggerSync = async () => {
    setSyncing(true);
    try {
      await daemonCall('sync.trigger', {});
      showToast('正在后台同步全部账号…');
    } catch (e) {
      showToast(`同步失败：${String(e)}`);
    } finally {
      setTimeout(() => setSyncing(false), 1200);
    }
  };

  const sidebarCollapsed = floatingRail && !railHovered;

  return (
    <div className="lg-root flex h-screen w-screen flex-col overflow-hidden text-slate-900 dark:text-slate-100">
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
            <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-gradient-to-br from-blue-600 to-sky-500 text-xs font-bold text-white shadow-sm">
              思
            </div>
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

        <nav className="flex-1 space-y-0.5 overflow-x-hidden overflow-y-auto px-2.5 text-xs">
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
            active={scope === 'trash'}
            icon={<Trash2 className="h-4 w-4" />}
            label="已删除"
            collapsed={sidebarCollapsed}
            onClick={() => {
              setScope('trash');
              setActiveFolderId(null);
            }}
          />

          <div className="my-3 border-t border-slate-200/70 dark:border-slate-800/80" />

          <div className={`w-[196px] transition-opacity duration-200 ${sidebarCollapsed ? 'pointer-events-none opacity-0' : 'opacity-100 delay-100'}`}>
          <div className="flex items-center justify-between whitespace-nowrap px-2 pb-1 text-[11px] font-medium text-slate-400">
            <span>邮箱账号</span>
            <button
              onClick={() => setAccountModalOpen(true)}
              className="rounded p-0.5 hover:bg-black/5 hover:text-brand-600 dark:hover:bg-white/10"
              title="添加邮箱账号"
            >
              <Plus className="h-3.5 w-3.5" />
            </button>
          </div>

          {accounts.map((acc) => (
            <div key={acc.id} className="mb-2">
              <div className="flex items-center gap-2 whitespace-nowrap px-2 py-1 text-[11px] font-semibold text-slate-600 dark:text-slate-300">
                <span
                  className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                    acc.enabled ? 'bg-emerald-500' : 'bg-slate-400'
                  }`}
                />
                <span className="truncate">{acc.display_name || acc.email}</span>
              </div>
              <div className="ml-2 space-y-0.5">
                {(foldersByAccount.get(acc.id) ?? []).map((f) => (
                  <button
                    key={f.id}
                    onClick={() => {
                      setScope('folder');
                      setActiveFolderId(f.id);
                    }}
                    className={`flex w-full items-center justify-between whitespace-nowrap rounded-lg px-2.5 py-1.5 text-[11px] transition ${
                      scope === 'folder' && activeFolderId === f.id
                        ? 'bg-brand-600/10 font-semibold text-brand-700 dark:bg-brand-500/20 dark:text-blue-300'
                        : 'text-slate-600 hover:bg-black/5 dark:text-slate-400 dark:hover:bg-white/5'
                    }`}
                  >
                    <span className="truncate">{f.display_name}</span>
                    {f.unread_count > 0 && (
                      <span className="rounded-full bg-brand-600/15 px-1.5 py-0.5 text-[10px] font-semibold text-brand-700 dark:text-blue-300">
                        {f.unread_count}
                      </span>
                    )}
                  </button>
                ))}
              </div>
            </div>
          ))}
          </div>
        </nav>

        <div className="flex items-center justify-between overflow-hidden border-t border-slate-200/60 px-2.5 py-2.5 text-xs dark:border-slate-800/80">
          <button
            onClick={() => setAccountModalOpen(true)}
            title="添加账号"
            className={`inline-flex shrink-0 items-center whitespace-nowrap rounded-lg py-1.5 text-slate-600 hover:bg-black/5 dark:text-slate-300 dark:hover:bg-white/5 ${
              sidebarCollapsed ? 'hidden' : 'gap-1.5 px-2'
            }`}
          >
            <Plus className="h-3.5 w-3.5 shrink-0" />
            <span>添加账号</span>
          </button>
          <button
            onClick={() => setSettingsOpen(true)}
            title="设置与性能监控"
            className={`flex h-9 w-10 shrink-0 items-center justify-center rounded-xl text-slate-500 hover:bg-black/5 dark:text-slate-400 dark:hover:bg-white/10 ${
              sidebarCollapsed ? 'mx-auto' : ''
            }`}
          >
            <Settings className="h-4 w-4" />
          </button>
        </div>
      </aside>
      </div>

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
              {scope === 'trash' && messages.length > 0 && (
                <button
                  onClick={handleEmptyTrash}
                  className="mr-1 rounded-md bg-rose-50 px-2 py-0.5 text-[11px] font-medium text-rose-600 transition hover:bg-rose-100 dark:bg-rose-950/50 dark:text-rose-300 dark:hover:bg-rose-900/60"
                  title="彻底清空已删除邮件"
                >
                  清空已删除
                </button>
              )}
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

        <div ref={listParentRef} className="relative flex-1 overflow-y-auto">
          {messages.length === 0 ? (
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
                const msg = messages[vRow.index];
                const selected = msg.id === selectedId;
                return (
                  <button
                    key={msg.id}
                    onClick={() => setSelectedId(msg.id)}
                    style={{
                      position: 'absolute',
                      top: 0,
                      left: 0,
                      width: '100%',
                      height: `${vRow.size}px`,
                      transform: `translateY(${vRow.start}px)`,
                    }}
                    className={`relative flex items-center gap-3 border-b border-slate-100 px-3.5 text-left transition dark:border-white/[0.05] ${
                      selected
                        ? 'row-selected'
                        : 'hover:bg-slate-50 dark:hover:bg-white/[0.04]'
                    }`}
                  >
                    {!msg.is_read && (
                      <span className="absolute left-1 top-3 bottom-3 w-[3px] rounded-full bg-brand-500" />
                    )}
                    <div
                      className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-xs font-semibold text-white shadow-sm"
                      style={{ backgroundColor: avatarColor(msg.from_addr || msg.from_name) }}
                    >
                      {(msg.from_name || msg.from_addr || '?')[0].toUpperCase()}
                    </div>
                    <div className="min-w-0 flex-1">
                    <div className="flex w-full items-center justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-1.5">
                        <span
                          className={`truncate text-xs ${
                            !msg.is_read
                              ? 'font-bold text-slate-900 dark:text-white'
                              : 'font-medium text-slate-700 dark:text-slate-200'
                          }`}
                        >
                          {msg.from_name || msg.from_addr}
                        </span>
                        {msg.thread_count > 1 && (
                          <span className="rounded bg-slate-200/80 px-1 text-[10px] font-medium text-slate-600 dark:bg-white/10 dark:text-slate-300">
                            {msg.thread_count}
                          </span>
                        )}
                      </div>
                      <span className="shrink-0 text-[10px] text-slate-400 dark:text-slate-500">
                        {formatRelativeTime(msg.sent_at)}
                      </span>
                    </div>

                    <div className="mt-0.5 flex w-full items-center gap-1.5">
                      <span
                        className={`truncate text-xs ${
                          !msg.is_read
                            ? 'font-semibold text-slate-800 dark:text-slate-100'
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
                      <div className="mt-0.5 truncate text-[11px] text-slate-500 dark:text-slate-400">
                        {msg.snippet}
                      </div>
                    )}
                    </div>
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
          onReply={(msg, mode) => {
            setComposeMode(mode);
            setComposeReplyTo(msg);
            setComposeOpen(true);
          }}
          onRefresh={refreshMetaAndList}
          onToast={showToast}
        />
      </main>
      </div>

      {/* Modals */}
      <ComposeModal
        open={composeOpen}
        accounts={accounts}
        replyTo={composeReplyTo}
        mode={composeMode}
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
        onClose={() => setAccountModalOpen(false)}
        onAdded={refreshMetaAndList}
        onToast={showToast}
      />

      {config && (
        <SettingsModal
          open={settingsOpen}
          config={config}
          dataDir={dataDir}
          portable={portable}
          glassStyle={glassStyle}
          onGlassStyleChange={setGlassStyle}
          glassIntensity={glassIntensity}
          onGlassIntensityChange={setGlassIntensity}
          floatingRail={floatingRail}
          onFloatingRailChange={setFloatingRail}
          onClose={() => setSettingsOpen(false)}
          onConfigSaved={setConfig}
          onThemePreview={(theme) => setConfig((prev) => (prev ? { ...prev, theme } : prev))}
          onToast={showToast}
        />
      )}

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

      {/* Toast feedback */}
      {toast && !undoBanner && (
        <div className="glass-pill fixed bottom-5 left-1/2 z-50 -translate-x-1/2 rounded-2xl px-4 py-2 text-xs font-medium text-slate-900 dark:text-white">
          {toast}
        </div>
      )}
    </div>
  );
}

const AVATAR_PALETTE = [
  '#22c55e', '#3b82f6', '#8b5cf6', '#ec4899',
  '#f59e0b', '#06b6d4', '#14b8a6', '#ef4444',
];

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
    className={`relative flex h-10 w-full items-center justify-between overflow-hidden rounded-xl transition-colors duration-200 ${
      active
        ? 'nav-active-pill font-semibold'
        : 'text-slate-700 hover:bg-black/[0.05] dark:text-slate-300 dark:hover:bg-white/[0.07]'
    }`}
  >
    <span className="flex min-w-0 items-center">
      <span className="relative flex h-10 w-10 shrink-0 items-center justify-center">
        {icon}
        {collapsed && typeof badge === 'number' && badge > 0 && (
          <span className="absolute right-1 top-1 flex h-4 min-w-4 items-center justify-center rounded-full bg-rose-500 px-1 text-[9px] font-bold leading-none text-white shadow-sm ring-2 ring-white/80 dark:ring-[#221f28]">
            {badge > 99 ? '99+' : badge}
          </span>
        )}
      </span>
      <span
        className={`whitespace-nowrap pr-2 transition-opacity duration-200 ${
          collapsed ? 'pointer-events-none opacity-0' : 'opacity-100 delay-75'
        }`}
      >
        {label}
      </span>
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
