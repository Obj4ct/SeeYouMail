import React, { useMemo, useState } from 'react';
import {
  BookUser,
  Check,
  Mail,
  Pencil,
  Plus,
  Search,
  Send,
  Trash2,
  X,
} from 'lucide-react';
import { formatRelativeTime } from '../api';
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

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return contacts;
    return contacts.filter(
      (c) =>
        c.email.toLowerCase().includes(q) ||
        (c.note || '').toLowerCase().includes(q)
    );
  }, [contacts, query]);

  const allFilteredSelected =
    filtered.length > 0 && filtered.every((c) => selectedEmails.has(c.email));

  const toggleSelect = (email: string) => {
    setSelectedEmails((prev) => {
      const next = new Set(prev);
      if (next.has(email)) {
        next.delete(email);
      } else {
        next.add(email);
      }
      return next;
    });
  };

  const toggleSelectAll = () => {
    if (allFilteredSelected) {
      setSelectedEmails(new Set());
    } else {
      setSelectedEmails(new Set(filtered.map((c) => c.email)));
    }
  };

  const openAdd = () => {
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

  return (
    <div className="flex h-full flex-col">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-slate-200/70 px-6 py-4 dark:border-white/[0.07]">
        <div className="flex items-center gap-2.5">
          <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-brand-600/10 text-brand-600 dark:bg-brand-500/20 dark:text-blue-300">
            <BookUser className="h-5 w-5" />
          </div>
          <div>
            <div className="flex items-center gap-2">
              <h1 className="text-base font-semibold text-slate-900 dark:text-slate-100">
                已保存联系人
              </h1>
              <span className="rounded-full bg-slate-100 px-2 py-0.5 text-[11px] font-medium text-slate-500 dark:bg-white/10 dark:text-slate-300">
                {contacts.length} 位
              </span>
            </div>
            <p className="text-[11px] text-slate-400">
              管理常用收件人备注，支持勾选多位一键发邮件
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2">
          <div className="relative w-56">
            <Search className="pointer-events-none absolute left-2.5 top-2 h-3.5 w-3.5 text-slate-400" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索备注或邮箱…"
              className="w-full rounded-xl border border-slate-200/80 bg-slate-100/80 py-1.5 pl-8 pr-7 text-xs outline-none placeholder:text-slate-400 focus:border-brand-500 focus:bg-white dark:border-white/10 dark:bg-white/[0.06] dark:text-slate-100 dark:focus:bg-white/[0.1]"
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
          <button
            type="button"
            onClick={openAdd}
            className="inline-flex items-center gap-1.5 rounded-xl bg-brand-600 px-3.5 py-1.5 text-xs font-semibold text-white shadow-sm transition hover:bg-brand-700"
          >
            <Plus className="h-3.5 w-3.5" />
            新增联系人
          </button>
        </div>
      </div>

      {/* Add / Edit Form */}
      {editorMode !== 'closed' && (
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
            <button
              type="button"
              onClick={handleBatchDelete}
              className="inline-flex items-center gap-1 rounded-lg bg-rose-600/90 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-rose-700"
            >
              <Trash2 className="h-3.5 w-3.5" />
              删除所选
            </button>
          </div>
        </div>
      )}

      {/* Contact List */}
      <div className="flex-1 overflow-y-auto px-6 py-4">
        {contacts.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 text-center text-slate-400">
            <div className="rounded-2xl border border-slate-200/70 bg-slate-50/70 p-4 dark:border-slate-800 dark:bg-slate-900/50">
              <BookUser className="h-8 w-8 text-brand-500" />
            </div>
            <div className="text-sm font-medium text-slate-600 dark:text-slate-300">
              还没有保存任何联系人
            </div>
            <div className="max-w-sm text-xs text-slate-400">
              点击上方「新增联系人」，或在写邮件时点击收件人标签上的书签图标即可保存到这里。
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
        ) : filtered.length === 0 ? (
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
                <span>全选 ({filtered.length})</span>
              </label>
              <span>勾选多位可批量发邮件</span>
            </div>

            {filtered.map((c) => {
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
        )}
      </div>
    </div>
  );
};
