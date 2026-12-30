import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  BookmarkPlus,
  BookUser,
  Building2,
  Check,
  ChevronDown,
  ChevronRight,
  FolderTree,
  Mail,
  Pencil,
  Phone,
  Plus,
  RefreshCw,
  Search,
  Send,
  Trash2,
  Users,
  X,
} from 'lucide-react';
import { daemonCall, formatRelativeTime } from '../api';
import type { AccountDirectory, ContactsSyncResult, DirectoryContact } from '../types';
import { isValidEmail, type SavedContact } from './RecipientInput';

const AVATAR_PALETTE = [
  '#2563EB',
  '#7C3AED',
  '#059669',
  '#D97706',
  '#DC2626',
  '#0891B2',
  '#4F46E5',
  '#DB2777',
];

function avatarColor(seed: string): string {
  let hash = 0;
  for (let i = 0; i < seed.length; i++) {
    hash = (hash * 31 + seed.charCodeAt(i)) | 0;
  }
  return AVATAR_PALETTE[Math.abs(hash) % AVATAR_PALETTE.length];
}

interface OrgTreeNode {
  name: string;
  fullPath: string;
  children: OrgTreeNode[];
  count: number;
}

function buildOrgTree(contacts: DirectoryContact[]): OrgTreeNode[] {
  const rootMap = new Map<string, OrgTreeNode>();

  const ensureChild = (
    siblings: Map<string, OrgTreeNode>,
    name: string,
    fullPath: string
  ): OrgTreeNode => {
    let node = siblings.get(name);
    if (!node) {
      node = { name, fullPath, children: [], count: 0 };
      siblings.set(name, node);
    }
    return node;
  };

  for (const c of contacts) {
    const raw = (c.group_path || '').trim();
    const parts = raw
      ? raw
          .split('/')
          .map((s) => s.trim())
          .filter(Boolean)
      : ['未分组'];

    let currentMap = rootMap;
    let accPath = '';
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      accPath = accPath ? `${accPath}/${part}` : part;
      const node = ensureChild(currentMap, part, accPath);
      node.count += 1;
      if (i < parts.length - 1) {
        const childMap = new Map<string, OrgTreeNode>();
        for (const ch of node.children) {
          childMap.set(ch.name, ch);
        }
        const nextName = parts[i + 1];
        const nextPath = `${accPath}/${nextName}`;
        if (!childMap.has(nextName)) {
          const nextNode: OrgTreeNode = {
            name: nextName,
            fullPath: nextPath,
            children: [],
            count: 0,
          };
          node.children.push(nextNode);
          childMap.set(nextName, nextNode);
        }
        currentMap = childMap;
      }
    }
  }

  const sortNodes = (nodes: OrgTreeNode[]): OrgTreeNode[] => {
    nodes.sort((a, b) => a.name.localeCompare(b.name, 'zh-CN'));
    for (const n of nodes) {
      sortNodes(n.children);
    }
    return nodes;
  };

  return sortNodes(Array.from(rootMap.values()));
}

type SelectedTreeScope =
  | { kind: 'personal_all' }
  | { kind: 'account_all'; accountId: string }
  | { kind: 'account_group'; accountId: string; groupPath: string };

interface Props {
  contacts: SavedContact[];
  onSaveContact: (email: string, note: string, originalEmail?: string) => void;
  onDeleteContacts: (emails: string[]) => void;
  onComposeTo: (emails: string[]) => void;
  onToast: (text: string) => void;
}

export const ContactsView: React.FC<Props> = ({
  contacts,
  onSaveContact,
  onDeleteContacts,
  onComposeTo,
  onToast,
}) => {
  const [query, setQuery] = useState('');
  const [selectedEmails, setSelectedEmails] = useState<Set<string>>(new Set());
  const [editorMode, setEditorMode] = useState<'closed' | 'add' | 'edit'>('closed');
  const [editingOriginalEmail, setEditingOriginalEmail] = useState<string | null>(null);
  const [emailInput, setEmailInput] = useState('');
  const [noteInput, setNoteInput] = useState('');

  const [directories, setDirectories] = useState<AccountDirectory[]>([]);
  const [loadingDirs, setLoadingDirs] = useState(false);
  const [syncingDirId, setSyncingDirId] = useState<string | null>(null);
  const [treeScope, setTreeScope] = useState<SelectedTreeScope>({ kind: 'personal_all' });
  const [expandedKeys, setExpandedKeys] = useState<Set<string>>(() => new Set());

  const loadDirectories = useCallback(async () => {
    setLoadingDirs(true);
    try {
      const list = await daemonCall<AccountDirectory[]>('contacts.directory_list', {});
      setDirectories(list);
      // Auto-expand enterprise accounts on first load
      setExpandedKeys((prev) => {
        if (prev.size > 0) return prev;
        const next = new Set<string>();
        for (const d of list) {
          next.add(`acc:${d.account_id}`);
        }
        return next;
      });
    } catch {
      // ignore if daemon unavailable
    } finally {
      setLoadingDirs(false);
    }
  }, []);

  useEffect(() => {
    loadDirectories();
  }, [loadDirectories]);

  const handleSyncDirectory = async (accountId?: string) => {
    const key = accountId ?? 'all';
    if (syncingDirId) return;
    setSyncingDirId(key);
    try {
      const res = await daemonCall<ContactsSyncResult>(
        'contacts.sync',
        accountId ? { account_id: accountId } : {}
      );
      await loadDirectories();
      onToast(res.message);
    } catch (e) {
      onToast(`同步通讯录失败：${String(e)}`);
    } finally {
      setSyncingDirId(null);
    }
  };

  const toggleExpand = (key: string) => {
    setExpandedKeys((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const selectScope = (next: SelectedTreeScope) => {
    setTreeScope(next);
    setSelectedEmails(new Set());
  };

  const savedEmailSet = useMemo(
    () => new Set(contacts.map((c) => c.email.toLowerCase())),
    [contacts]
  );

  const treesByAccount = useMemo(() => {
    const map = new Map<string, OrgTreeNode[]>();
    for (const dir of directories) {
      map.set(dir.account_id, buildOrgTree(dir.contacts));
    }
    return map;
  }, [directories]);

  const activeDirectory = useMemo(() => {
    if (treeScope.kind === 'personal_all') return null;
    return directories.find((d) => d.account_id === treeScope.accountId) ?? null;
  }, [directories, treeScope]);

  // Filtered personal contacts
  const filteredPersonal = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return contacts;
    return contacts.filter(
      (c) =>
        c.email.toLowerCase().includes(q) ||
        (c.note || '').toLowerCase().includes(q)
    );
  }, [contacts, query]);

  // Filtered enterprise / directory contacts for current account or group node
  const filteredDirectoryContacts = useMemo(() => {
    if (!activeDirectory) return [];
    let list = activeDirectory.contacts;
    if (treeScope.kind === 'account_group') {
      const target = treeScope.groupPath;
      list = list.filter((c) => {
        const gp = (c.group_path || '').trim() || '未分组';
        return gp === target || gp.startsWith(`${target}/`);
      });
    }
    const q = query.trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      (c) =>
        c.email.toLowerCase().includes(q) ||
        c.display_name.toLowerCase().includes(q) ||
        c.group_path.toLowerCase().includes(q) ||
        c.title.toLowerCase().includes(q)
    );
  }, [activeDirectory, treeScope, query]);

  const currentEmails = useMemo(() => {
    if (treeScope.kind === 'personal_all') {
      return filteredPersonal.map((c) => c.email);
    }
    return filteredDirectoryContacts.map((c) => c.email);
  }, [treeScope.kind, filteredPersonal, filteredDirectoryContacts]);

  const allFilteredSelected =
    currentEmails.length > 0 && currentEmails.every((email) => selectedEmails.has(email));

  const toggleSelect = (email: string) => {
    setSelectedEmails((prev) => {
      const next = new Set(prev);
      if (next.has(email)) next.delete(email);
      else next.add(email);
      return next;
    });
  };

  const toggleSelectAll = () => {
    if (allFilteredSelected) {
      setSelectedEmails(new Set());
    } else {
      setSelectedEmails(new Set(currentEmails));
    }
  };

  const openAdd = () => {
    setTreeScope({ kind: 'personal_all' });
    setEditorMode('add');
    setEditingOriginalEmail(null);
    setEmailInput('');
    setNoteInput('');
  };

  const openEdit = (contact: SavedContact) => {
    setEditorMode('edit');
    setEditingOriginalEmail(contact.email);
    setEmailInput(contact.email);
    setNoteInput(contact.note || '');
  };

  const closeEditor = () => {
    setEditorMode('closed');
    setEditingOriginalEmail(null);
    setEmailInput('');
    setNoteInput('');
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const cleanEmail = emailInput.replace(/\s+/g, '').trim();
    const cleanNote = noteInput.trim();
    if (!isValidEmail(cleanEmail)) {
      onToast('邮箱格式不正确，请输入有效邮箱（示例：name@example.com）');
      return;
    }
    onSaveContact(cleanEmail, cleanNote, editingOriginalEmail ?? undefined);
    onToast(
      editorMode === 'edit'
        ? `已更新联系人：${cleanNote || cleanEmail}`
        : `已添加联系人：${cleanNote || cleanEmail}`
    );
    closeEditor();
  };

  const handleBatchDelete = () => {
    const list = Array.from(selectedEmails);
    if (list.length === 0) return;
    onDeleteContacts(list);
    setSelectedEmails(new Set());
    onToast(`已删除 ${list.length} 位联系人`);
  };

  const handleBatchCompose = () => {
    const list = Array.from(selectedEmails);
    if (list.length === 0) return;
    onComposeTo(list);
  };

  const renderOrgNodes = (accountId: string, nodes: OrgTreeNode[], depth: number) =>
    nodes.map((node) => {
      const nodeKey = `grp:${accountId}:${node.fullPath}`;
      const hasChildren = node.children.length > 0;
      const expanded = expandedKeys.has(nodeKey);
      const isSelected =
        treeScope.kind === 'account_group' &&
        treeScope.accountId === accountId &&
        treeScope.groupPath === node.fullPath;

      return (
        <div key={nodeKey}>
          <div
            onClick={() =>
              selectScope({
                kind: 'account_group',
                accountId,
                groupPath: node.fullPath,
              })
            }
            style={{ paddingLeft: `${depth * 14 + 10}px` }}
            className={`flex cursor-pointer items-center justify-between gap-1 rounded-lg py-1.5 pr-2 text-xs transition ${
              isSelected
                ? 'bg-brand-600/12 font-semibold text-brand-700 dark:bg-brand-500/20 dark:text-blue-300'
                : 'text-slate-600 hover:bg-black/5 dark:text-slate-300 dark:hover:bg-white/5'
            }`}
          >
            <div className="flex min-w-0 items-center gap-1">
              {hasChildren ? (
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    toggleExpand(nodeKey);
                  }}
                  className="rounded p-0.5 text-slate-400 hover:bg-black/5 dark:hover:bg-white/10"
                >
                  {expanded ? (
                    <ChevronDown className="h-3 w-3" />
                  ) : (
                    <ChevronRight className="h-3 w-3" />
                  )}
                </button>
              ) : (
                <span className="inline-block w-4 shrink-0" />
              )}
              <span className="truncate" title={node.fullPath}>
                {node.name}
              </span>
            </div>
            <span className="shrink-0 text-[10px] text-slate-400">{node.count}</span>
          </div>
          {hasChildren && expanded && renderOrgNodes(accountId, node.children, depth + 1)}
        </div>
      );
    });

  const headerTitle =
    treeScope.kind === 'personal_all'
      ? '所有联系人'
      : treeScope.kind === 'account_all'
        ? activeDirectory
          ? `${activeDirectory.account_display_name || activeDirectory.domain} (${activeDirectory.account_email})`
          : '企业通讯录'
        : treeScope.groupPath.split('/').pop() || treeScope.groupPath;

  const headerSubtitle =
    treeScope.kind === 'personal_all'
      ? '管理个人常用收件人备注，支持勾选多位一键发邮件'
      : activeDirectory
        ? treeScope.kind === 'account_group'
          ? `${activeDirectory.account_email} · ${treeScope.groupPath}`
          : `${activeDirectory.domain} · CardDAV 同步 ${activeDirectory.synced_count} 位 · 同域名往来聚合 ${activeDirectory.inferred_count} 位`
        : '';

  const activeCount =
    treeScope.kind === 'personal_all' ? contacts.length : filteredDirectoryContacts.length;

  return (
    <div className="flex h-full min-w-0">
      {/* Left Directory Tree Sidebar (Personal + Enterprise grouped by email account) */}
      <aside className="flex w-64 shrink-0 flex-col border-r border-slate-200/70 bg-slate-50/40 dark:border-white/[0.07] dark:bg-white/[0.015]">
        <div className="flex items-center justify-between border-b border-slate-200/70 px-3 py-2.5 dark:border-white/[0.07]">
          <span className="text-xs font-semibold text-slate-700 dark:text-slate-200">
            通讯录分类
          </span>
          <div className="flex items-center gap-1">
            <button
              type="button"
              onClick={openAdd}
              title="新增个人联系人"
              className="rounded-lg p-1.5 text-slate-500 transition hover:bg-black/5 hover:text-brand-600 dark:text-slate-400 dark:hover:bg-white/10 dark:hover:text-blue-300"
            >
              <Plus className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              onClick={() => handleSyncDirectory()}
              disabled={syncingDirId !== null}
              title="同步所有邮箱的远端企业通讯录（CardDAV）并刷新同域名聚合"
              className="rounded-lg p-1.5 text-slate-500 transition hover:bg-black/5 hover:text-brand-600 disabled:opacity-50 dark:text-slate-400 dark:hover:bg-white/10 dark:hover:text-blue-300"
            >
              <RefreshCw
                className={`h-3.5 w-3.5 ${
                  syncingDirId === 'all' || loadingDirs ? 'animate-spin text-brand-600' : ''
                }`}
              />
            </button>
          </div>
        </div>

        <div className="p-2.5 pb-1.5">
          <div className="relative">
            <Search className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-slate-400" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索联系人、邮箱或部门…"
              className="w-full rounded-xl border border-slate-200/80 bg-white/80 py-1.5 pl-8 pr-7 text-xs outline-none placeholder:text-slate-400 focus:border-brand-500 focus:bg-white dark:border-white/10 dark:bg-white/[0.06] dark:text-slate-100 dark:focus:bg-white/[0.1]"
            />
            {query && (
              <button
                type="button"
                onClick={() => setQuery('')}
                className="absolute right-2 top-1.5 rounded p-0.5 text-slate-400 hover:text-slate-600 dark:hover:text-slate-200"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            )}
          </div>
        </div>

        <div className="flex-1 space-y-3 overflow-y-auto px-2 py-2 text-xs">
          {/* Personal Section */}
          <div>
            <div className="px-2 pb-1 text-[11px] font-medium text-slate-400">个人</div>
            <button
              type="button"
              onClick={() => selectScope({ kind: 'personal_all' })}
              className={`flex w-full items-center justify-between rounded-lg px-2.5 py-2 text-left transition ${
                treeScope.kind === 'personal_all'
                  ? 'bg-brand-600/12 font-semibold text-brand-700 dark:bg-brand-500/20 dark:text-blue-300'
                  : 'text-slate-700 hover:bg-black/5 dark:text-slate-300 dark:hover:bg-white/5'
              }`}
            >
              <span className="flex items-center gap-2 truncate">
                <Users className="h-3.5 w-3.5 shrink-0 opacity-75" />
                <span className="truncate">所有联系人</span>
              </span>
              <span className="rounded-full bg-black/5 px-1.5 py-0.5 text-[10px] font-medium text-slate-500 dark:bg-white/10 dark:text-slate-300">
                {contacts.length}
              </span>
            </button>
          </div>

          {/* Enterprise / Per-Account Directory Section */}
          <div>
            <div className="flex items-center justify-between px-2 pb-1 text-[11px] font-medium text-slate-400">
              <span>企业 / 邮箱通讯录</span>
            </div>

            {directories.length === 0 ? (
              <div className="px-2.5 py-2 text-[11px] leading-relaxed text-slate-400">
                添加企业域名邮箱后，将自动按邮箱分类展示联系人组。
              </div>
            ) : (
              <div className="space-y-1">
                {directories.map((dir) => {
                  const accKey = `acc:${dir.account_id}`;
                  const expanded = expandedKeys.has(accKey);
                  const nodes = treesByAccount.get(dir.account_id) ?? [];
                  const isAccountSelected =
                    treeScope.kind === 'account_all' &&
                    treeScope.accountId === dir.account_id;
                  const label =
                    dir.account_display_name &&
                    dir.account_display_name !== dir.account_email
                      ? `${dir.account_display_name} (${dir.account_email})`
                      : `${dir.domain} (${dir.account_email})`;

                  return (
                    <div key={dir.account_id} className="space-y-0.5">
                      <div
                        onClick={() =>
                          selectScope({
                            kind: 'account_all',
                            accountId: dir.account_id,
                          })
                        }
                        className={`group flex cursor-pointer items-center justify-between gap-1 rounded-lg px-1.5 py-1.5 transition ${
                          isAccountSelected
                            ? 'bg-brand-600/12 font-semibold text-brand-700 dark:bg-brand-500/20 dark:text-blue-300'
                            : 'text-slate-700 hover:bg-black/5 dark:text-slate-200 dark:hover:bg-white/5'
                        }`}
                      >
                        <div className="flex min-w-0 items-center gap-1">
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              toggleExpand(accKey);
                            }}
                            className="rounded p-0.5 text-slate-400 hover:bg-black/5 dark:hover:bg-white/10"
                          >
                            {expanded ? (
                              <ChevronDown className="h-3.5 w-3.5" />
                            ) : (
                              <ChevronRight className="h-3.5 w-3.5" />
                            )}
                          </button>
                          <Building2 className="h-3.5 w-3.5 shrink-0 text-brand-600/80 dark:text-blue-400/80" />
                          <span className="truncate text-[11px]" title={label}>
                            {label}
                          </span>
                        </div>
                        <div className="flex shrink-0 items-center gap-1">
                          <button
                            type="button"
                            onClick={(e) => {
                              e.stopPropagation();
                              handleSyncDirectory(dir.account_id);
                            }}
                            disabled={syncingDirId !== null}
                            title={`同步 ${dir.account_email} 的远端企业通讯录`}
                            className="rounded p-0.5 text-slate-400 opacity-0 transition hover:bg-black/10 hover:text-brand-600 group-hover:opacity-100 disabled:opacity-50 dark:hover:bg-white/10 dark:hover:text-blue-300"
                          >
                            <RefreshCw
                              className={`h-3 w-3 ${
                                syncingDirId === dir.account_id
                                  ? 'animate-spin text-brand-600 opacity-100'
                                  : ''
                              }`}
                            />
                          </button>
                          <span className="text-[10px] text-slate-400">
                            {dir.contacts.length}
                          </span>
                        </div>
                      </div>

                      {expanded &&
                        (nodes.length > 0 ? (
                          <div className="space-y-0.5">
                            {renderOrgNodes(dir.account_id, nodes, 1)}
                          </div>
                        ) : (
                          <div className="py-1 pl-7 pr-2 text-[11px] text-slate-400">
                            暂无联系人组，可点击右侧同步按钮探测远端通讯录
                          </div>
                        ))}
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      </aside>

      {/* Right Contact List Panel */}
      <div className="flex min-w-0 flex-1 flex-col">
        {/* Header */}
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-slate-200/70 px-6 py-4 dark:border-white/[0.07]">
          <div className="flex min-w-0 items-center gap-2.5">
            <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-brand-600/10 text-brand-600 dark:bg-brand-500/20 dark:text-blue-300">
              {treeScope.kind === 'personal_all' ? (
                <BookUser className="h-5 w-5" />
              ) : (
                <FolderTree className="h-5 w-5" />
              )}
            </div>
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <h1 className="truncate text-base font-semibold text-slate-900 dark:text-slate-100">
                  {headerTitle}
                </h1>
                <span className="shrink-0 rounded-full bg-slate-100 px-2 py-0.5 text-[11px] font-medium text-slate-500 dark:bg-white/10 dark:text-slate-300">
                  {activeCount} 位
                </span>
              </div>
              <p className="truncate text-[11px] text-slate-400">{headerSubtitle}</p>
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-2">
            {treeScope.kind === 'personal_all' ? (
              <button
                type="button"
                onClick={openAdd}
                className="inline-flex items-center gap-1.5 rounded-xl bg-brand-600 px-3.5 py-1.5 text-xs font-semibold text-white shadow-sm transition hover:bg-brand-700"
              >
                <Plus className="h-3.5 w-3.5" />
                新增联系人
              </button>
            ) : (
              activeDirectory && (
                <button
                  type="button"
                  onClick={() => handleSyncDirectory(activeDirectory.account_id)}
                  disabled={syncingDirId !== null}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200/80 bg-white/80 px-3 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-slate-100 disabled:opacity-50 dark:border-white/10 dark:bg-white/[0.06] dark:text-slate-200 dark:hover:bg-white/10"
                >
                  <RefreshCw
                    className={`h-3.5 w-3.5 ${
                      syncingDirId === activeDirectory.account_id ? 'animate-spin text-brand-600' : ''
                    }`}
                  />
                  同步远端通讯录
                </button>
              )
            )}
          </div>
        </div>

        {/* Add / Edit Personal Contact Form */}
        {editorMode !== 'closed' && treeScope.kind === 'personal_all' && (
          <form
            onSubmit={handleSubmit}
            className="border-b border-blue-200/70 bg-blue-50/60 px-6 py-3.5 dark:border-blue-500/20 dark:bg-blue-950/30"
          >
            <div className="mb-2 flex items-center justify-between">
              <span className="text-xs font-semibold text-blue-900 dark:text-blue-200">
                {editorMode === 'edit' ? '编辑联系人' : '新增联系人'}
              </span>
              <button
                type="button"
                onClick={closeEditor}
                className="rounded p-1 text-slate-400 hover:bg-black/5 hover:text-slate-700 dark:hover:bg-white/10"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
            <div className="flex flex-wrap items-center gap-2.5">
              <input
                autoFocus
                type="text"
                value={emailInput}
                onChange={(e) => setEmailInput(e.target.value)}
                placeholder="邮箱地址，例如 name@example.com"
                className="min-w-[220px] flex-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs outline-none focus:border-brand-500 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100"
              />
              <input
                type="text"
                value={noteInput}
                onChange={(e) => setNoteInput(e.target.value)}
                placeholder="备注名（可选，如：老板 / 财务）"
                className="min-w-[180px] flex-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs outline-none focus:border-brand-500 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100"
              />
              <div className="flex items-center gap-1.5">
                <button
                  type="submit"
                  className="inline-flex items-center gap-1 rounded-xl bg-brand-600 px-3.5 py-1.5 text-xs font-semibold text-white transition hover:bg-brand-700"
                >
                  <Check className="h-3.5 w-3.5" />
                  {editorMode === 'edit' ? '保存修改' : '确认添加'}
                </button>
                <button
                  type="button"
                  onClick={closeEditor}
                  className="rounded-xl px-3 py-1.5 text-xs font-medium text-slate-600 hover:bg-black/5 dark:text-slate-300 dark:hover:bg-white/10"
                >
                  取消
                </button>
              </div>
            </div>
          </form>
        )}

        {/* Batch Action Bar */}
        {selectedEmails.size > 0 && (
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-200/70 bg-slate-50/80 px-6 py-2.5 text-xs dark:border-white/[0.06] dark:bg-white/[0.03]">
            <div className="flex items-center gap-3">
              <span className="font-medium text-slate-700 dark:text-slate-200">
                已选择 {selectedEmails.size} 位联系人
              </span>
              <button
                type="button"
                onClick={toggleSelectAll}
                className="text-[11px] text-brand-600 hover:underline dark:text-blue-300"
              >
                {allFilteredSelected ? '取消全选' : '全选当前列表'}
              </button>
              <button
                type="button"
                onClick={() => setSelectedEmails(new Set())}
                className="text-[11px] text-slate-400 hover:text-slate-600 dark:hover:text-slate-200"
              >
                清空选择
              </button>
            </div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={handleBatchCompose}
                className="inline-flex items-center gap-1.5 rounded-lg bg-brand-600 px-3 py-1.5 text-xs font-semibold text-white shadow-sm transition hover:bg-brand-700"
              >
                <Send className="h-3.5 w-3.5" />
                发邮件 ({selectedEmails.size})
              </button>
              {treeScope.kind === 'personal_all' && (
                <button
                  type="button"
                  onClick={handleBatchDelete}
                  className="inline-flex items-center gap-1 rounded-lg bg-rose-600/90 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-rose-700"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                  删除所选
                </button>
              )}
            </div>
          </div>
        )}

        {/* Contact List Body */}
        <div className="flex-1 overflow-y-auto px-6 py-4">
          {treeScope.kind === 'personal_all' ? (
            contacts.length === 0 ? (
              <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-slate-400">
                <div className="rounded-2xl border border-slate-200/70 bg-slate-50/70 p-4 dark:border-slate-800 dark:bg-slate-900/50">
                  <BookUser className="h-8 w-8 text-brand-500" />
                </div>
                <div className="text-sm font-medium text-slate-600 dark:text-slate-300">
                  还没有保存任何个人联系人
                </div>
                <div className="max-w-sm text-xs text-slate-400">
                  点击上方「新增联系人」，或从左侧企业通讯录中一键保存到个人联系人。
                </div>
                <button
                  type="button"
                  onClick={openAdd}
                  className="mt-1 inline-flex items-center gap-1.5 rounded-xl bg-brand-600 px-4 py-2 text-xs font-semibold text-white shadow-sm transition hover:bg-brand-700"
                >
                  <Plus className="h-3.5 w-3.5" />
                  立即新增联系人
                </button>
              </div>
            ) : filteredPersonal.length === 0 ? (
              <div className="flex h-48 flex-col items-center justify-center gap-2 text-xs text-slate-400">
                <Search className="h-6 w-6 opacity-50" />
                <span>未找到匹配「{query}」的联系人</span>
              </div>
            ) : (
              <div className="space-y-2">
                <div className="flex items-center justify-between px-2 pb-1 text-[11px] text-slate-400">
                  <label className="inline-flex cursor-pointer items-center gap-2 select-none">
                    <input
                      type="checkbox"
                      checked={allFilteredSelected}
                      onChange={toggleSelectAll}
                      className="h-3.5 w-3.5 accent-brand-600"
                    />
                    <span>全选 ({filteredPersonal.length})</span>
                  </label>
                  <span>勾选多位可批量发邮件</span>
                </div>

                {filteredPersonal.map((c) => {
                  const checked = selectedEmails.has(c.email);
                  return (
                    <div
                      key={c.email}
                      className={`group flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5 transition ${
                        checked
                          ? 'border-brand-500/50 bg-blue-50/70 dark:border-blue-500/40 dark:bg-blue-950/35'
                          : 'border-slate-200/70 bg-white/70 hover:border-slate-300 hover:bg-slate-50/80 dark:border-white/[0.07] dark:bg-white/[0.02] dark:hover:bg-white/[0.05]'
                      }`}
                    >
                      <div className="flex min-w-0 flex-1 items-center gap-3">
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={() => toggleSelect(c.email)}
                          className="h-4 w-4 shrink-0 cursor-pointer accent-brand-600"
                        />
                        <div
                          className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full text-xs font-semibold text-white shadow-sm"
                          style={{ backgroundColor: avatarColor(c.email) }}
                        >
                          {(c.note || c.email)[0].toUpperCase()}
                        </div>
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-2">
                            <span className="truncate text-xs font-semibold text-slate-900 dark:text-slate-100">
                              {c.note || c.email}
                            </span>
                            {c.note && (
                              <span className="rounded bg-slate-100 px-1.5 py-0.5 text-[10px] text-slate-500 dark:bg-white/10 dark:text-slate-300">
                                备注
                              </span>
                            )}
                          </div>
                          <div className="mt-0.5 flex items-center gap-2 text-[11px] text-slate-500 dark:text-slate-400">
                            <Mail className="h-3 w-3 shrink-0 opacity-60" />
                            <span className="truncate font-mono">{c.email}</span>
                            {c.updatedAt > 0 && (
                              <span className="shrink-0 text-[10px] text-slate-400">
                                · 更新于 {formatRelativeTime(Math.floor(c.updatedAt / 1000))}
                              </span>
                            )}
                          </div>
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-1">
                        <button
                          type="button"
                          onClick={() => onComposeTo([c.email])}
                          className="inline-flex items-center gap-1 rounded-lg bg-brand-600/10 px-2.5 py-1.5 text-xs font-medium text-brand-700 transition hover:bg-brand-600 hover:text-white dark:bg-brand-500/20 dark:text-blue-200 dark:hover:bg-brand-600 dark:hover:text-white"
                        >
                          <Send className="h-3.5 w-3.5" />
                          发邮件
                        </button>
                        <button
                          type="button"
                          onClick={() => openEdit(c)}
                          title="编辑联系人"
                          className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-200/70 hover:text-slate-700 dark:hover:bg-white/10 dark:hover:text-slate-200"
                        >
                          <Pencil className="h-3.5 w-3.5" />
                        </button>
                        <button
                          type="button"
                          onClick={() => {
                            onDeleteContacts([c.email]);
                            setSelectedEmails((prev) => {
                              const next = new Set(prev);
                              next.delete(c.email);
                              return next;
                            });
                            onToast(`已删除联系人：${c.note || c.email}`);
                          }}
                          title="删除联系人"
                          className="rounded-lg p-1.5 text-slate-400 transition hover:bg-rose-50 hover:text-rose-600 dark:hover:bg-rose-950/40 dark:hover:text-rose-300"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )
          ) : filteredDirectoryContacts.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-slate-400">
              <div className="rounded-2xl border border-slate-200/70 bg-slate-50/70 p-4 dark:border-slate-800 dark:bg-slate-900/50">
                <Building2 className="h-8 w-8 text-brand-500" />
              </div>
              <div className="text-sm font-medium text-slate-600 dark:text-slate-300">
                {query ? `未找到匹配「${query}」的企业联系人` : '当前分组暂无联系人'}
              </div>
              {!query && activeDirectory && (
                <>
                  <div className="max-w-sm text-xs text-slate-400">
                    点击「同步远端通讯录」自动探测 {activeDirectory.domain} 的 CardDAV 企业通讯录；若服务器未开启 CardDAV，将自动聚合与该域名往来邮件中的同事。
                  </div>
                  <button
                    type="button"
                    onClick={() => handleSyncDirectory(activeDirectory.account_id)}
                    disabled={syncingDirId !== null}
                    className="mt-1 inline-flex items-center gap-1.5 rounded-xl bg-brand-600 px-4 py-2 text-xs font-semibold text-white shadow-sm transition hover:bg-brand-700 disabled:opacity-50"
                  >
                    <RefreshCw
                      className={`h-3.5 w-3.5 ${
                        syncingDirId === activeDirectory.account_id ? 'animate-spin' : ''
                      }`}
                    />
                    立即同步远端通讯录
                  </button>
                </>
              )}
            </div>
          ) : (
            <div className="space-y-2">
              <div className="flex items-center justify-between px-2 pb-1 text-[11px] text-slate-400">
                <label className="inline-flex cursor-pointer items-center gap-2 select-none">
                  <input
                    type="checkbox"
                    checked={allFilteredSelected}
                    onChange={toggleSelectAll}
                    className="h-3.5 w-3.5 accent-brand-600"
                  />
                  <span>全选 ({filteredDirectoryContacts.length})</span>
                </label>
                <span>勾选多位可批量发邮件</span>
              </div>

              {filteredDirectoryContacts.map((c) => {
                const checked = selectedEmails.has(c.email);
                const alreadySaved = savedEmailSet.has(c.email.toLowerCase());
                return (
                  <div
                    key={c.id}
                    className={`group flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5 transition ${
                      checked
                        ? 'border-brand-500/50 bg-blue-50/70 dark:border-blue-500/40 dark:bg-blue-950/35'
                        : 'border-slate-200/70 bg-white/70 hover:border-slate-300 hover:bg-slate-50/80 dark:border-white/[0.07] dark:bg-white/[0.02] dark:hover:bg-white/[0.05]'
                    }`}
                  >
                    <div className="flex min-w-0 flex-1 items-center gap-3">
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => toggleSelect(c.email)}
                        className="h-4 w-4 shrink-0 cursor-pointer accent-brand-600"
                      />
                      <div
                        className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full text-xs font-semibold text-white shadow-sm"
                        style={{ backgroundColor: avatarColor(c.email) }}
                      >
                        {(c.display_name || c.email)[0].toUpperCase()}
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="truncate text-xs font-semibold text-slate-900 dark:text-slate-100">
                            {c.display_name || c.email}
                          </span>
                          {c.title && (
                            <span className="rounded bg-slate-100 px-1.5 py-0.5 text-[10px] text-slate-500 dark:bg-white/10 dark:text-slate-300">
                              {c.title}
                            </span>
                          )}
                          {c.group_path && (
                            <span className="rounded bg-brand-600/10 px-1.5 py-0.5 text-[10px] text-brand-700 dark:bg-brand-500/20 dark:text-blue-300">
                              {c.group_path}
                            </span>
                          )}
                          <span className="rounded bg-slate-100/80 px-1.5 py-0.5 text-[10px] text-slate-400 dark:bg-white/[0.06]">
                            {c.source === 'carddav' ? '远端组织' : '往来聚合'}
                          </span>
                        </div>
                        <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[11px] text-slate-500 dark:text-slate-400">
                          <span className="inline-flex items-center gap-1 truncate font-mono">
                            <Mail className="h-3 w-3 shrink-0 opacity-60" />
                            {c.email}
                          </span>
                          {c.phone && (
                            <span className="inline-flex items-center gap-1 text-[10px] text-slate-400">
                              <Phone className="h-3 w-3 opacity-60" />
                              {c.phone}
                            </span>
                          )}
                        </div>
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-1">
                      <button
                        type="button"
                        onClick={() => onComposeTo([c.email])}
                        className="inline-flex items-center gap-1 rounded-lg bg-brand-600/10 px-2.5 py-1.5 text-xs font-medium text-brand-700 transition hover:bg-brand-600 hover:text-white dark:bg-brand-500/20 dark:text-blue-200 dark:hover:bg-brand-600 dark:hover:text-white"
                      >
                        <Send className="h-3.5 w-3.5" />
                        发邮件
                      </button>
                      <button
                        type="button"
                        disabled={alreadySaved}
                        onClick={() => {
                          onSaveContact(c.email, c.display_name || '');
                          onToast(`已保存到个人联系人：${c.display_name || c.email}`);
                        }}
                        title={alreadySaved ? '已在个人联系人中' : '保存到个人联系人'}
                        className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-200/70 hover:text-brand-600 disabled:opacity-40 dark:hover:bg-white/10 dark:hover:text-blue-300"
                      >
                        <BookmarkPlus className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </div>
  );
};
