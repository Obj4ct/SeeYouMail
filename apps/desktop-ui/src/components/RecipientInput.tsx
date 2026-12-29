import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Bookmark,
  BookmarkCheck,
  BookUser,
  Plus,
  Trash2,
  X,
} from 'lucide-react';

export interface SavedContact {
  email: string;
  note: string;
  updatedAt: number;
}

const STORAGE_KEY = 'seeyoumail.savedContacts';
const EMAIL_REGEX = /^[^\s@]+@[^\s@]+\.[^\s@]{2,}$/;

export function isValidEmail(raw: string): boolean {
  return EMAIL_REGEX.test(raw.trim());
}

export function loadSavedContacts(): SavedContact[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (x): x is SavedContact =>
        x && typeof x.email === 'string' && x.email.trim().length > 0
    );
  } catch {
    return [];
  }
}

export function saveSavedContacts(list: SavedContact[]): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(list));
  } catch {
    // ignore storage errors
  }
}

interface Props {
  values: string[];
  onChange: (next: string[]) => void;
  contacts: SavedContact[];
  onSaveContact: (email: string, note: string) => void;
  onDeleteContact: (email: string) => void;
  autoSaveNew?: boolean;
  placeholder?: string;
  onToast: (text: string) => void;
}

export const RecipientInput: React.FC<Props> = ({
  values,
  onChange,
  contacts,
  onSaveContact,
  onDeleteContact,
  autoSaveNew = false,
  placeholder = '输入邮箱或搜索备注，回车添加',
  onToast,
}) => {
  const [draft, setDraft] = useState('');
  const [formatError, setFormatError] = useState<string | null>(null);
  const [dropdownOpen, setDropdownOpen] = useState(false);
  const [highlightIdx, setHighlightIdx] = useState(0);
  const [editingNoteEmail, setEditingNoteEmail] = useState<string | null>(null);
  const [noteInput, setNoteInput] = useState('');

  const wrapRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const contactMap = useMemo(() => {
    const m = new Map<string, SavedContact>();
    for (const c of contacts) {
      m.set(c.email.toLowerCase(), c);
    }
    return m;
  }, [contacts]);

  const filteredContacts = useMemo(() => {
    const q = draft.trim().toLowerCase();
    const existing = new Set(values.map((v) => v.toLowerCase()));
    return contacts
      .filter((c) => !existing.has(c.email.toLowerCase()))
      .filter((c) => {
        if (!q) return true;
        return (
          c.email.toLowerCase().includes(q) ||
          (c.note || '').toLowerCase().includes(q)
        );
      })
      .slice(0, 8);
  }, [contacts, draft, values]);

  useEffect(() => {
    setHighlightIdx(0);
  }, [draft, dropdownOpen]);

  useEffect(() => {
    const onDocDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setDropdownOpen(false);
      }
    };
    document.addEventListener('mousedown', onDocDown);
    return () => document.removeEventListener('mousedown', onDocDown);
  }, []);

  const addEmail = (raw: string) => {
    const email = raw.trim();
    if (!email) return;
    if (!isValidEmail(email)) {
      const msg = `邮箱格式不正确：${email}（示例：name@example.com）`;
      setFormatError(msg);
      onToast(msg);
      return;
    }
    setFormatError(null);
    const exists = values.some((v) => v.toLowerCase() === email.toLowerCase());
    if (!exists) {
      onChange([...values, email]);
    }
    if (autoSaveNew && !contactMap.has(email.toLowerCase())) {
      onSaveContact(email, '');
    }
    setDraft('');
    setDropdownOpen(false);
  };

  const commitDraftTokens = (raw: string) => {
    const parts = raw
      .split(/[,;，；\s]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (parts.length === 0) return;
    const next = [...values];
    const invalid: string[] = [];
    let addedAny = false;
    for (const p of parts) {
      if (!isValidEmail(p)) {
        invalid.push(p);
        continue;
      }
      if (!next.some((v) => v.toLowerCase() === p.toLowerCase())) {
        next.push(p);
        addedAny = true;
      }
      if (autoSaveNew && !contactMap.has(p.toLowerCase())) {
        onSaveContact(p, '');
      }
    }
    if (addedAny) {
      onChange(next);
    }
    if (invalid.length > 0) {
      const msg = `邮箱格式不正确：${invalid.join('、')}（示例：name@example.com）`;
      setFormatError(msg);
      onToast(msg);
      setDraft(invalid.join(', '));
    } else {
      setFormatError(null);
      setDraft('');
    }
  };

  const removeAt = (email: string) => {
    onChange(values.filter((v) => v !== email));
  };

  const openNoteEditor = (email: string) => {
    const saved = contactMap.get(email.toLowerCase());
    setEditingNoteEmail(email);
    setNoteInput(saved?.note ?? '');
  };

  const confirmSaveNote = () => {
    if (!editingNoteEmail) return;
    onSaveContact(editingNoteEmail, noteInput.trim());
    onToast(
      noteInput.trim()
        ? `已保存联系人：${noteInput.trim()} (${editingNoteEmail})`
        : `已保存联系人：${editingNoteEmail}`
    );
    setEditingNoteEmail(null);
    setNoteInput('');
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'ArrowDown' && dropdownOpen && filteredContacts.length > 0) {
      e.preventDefault();
      setHighlightIdx((i) => (i + 1) % filteredContacts.length);
      return;
    }
    if (e.key === 'ArrowUp' && dropdownOpen && filteredContacts.length > 0) {
      e.preventDefault();
      setHighlightIdx((i) => (i - 1 + filteredContacts.length) % filteredContacts.length);
      return;
    }
    if (e.key === 'Enter') {
      e.preventDefault();
      if (dropdownOpen && filteredContacts.length > 0 && draft.trim() && !draft.includes('@')) {
        addEmail(filteredContacts[highlightIdx].email);
        return;
      }
      if (draft.trim()) {
        commitDraftTokens(draft);
        return;
      }
      if (dropdownOpen && filteredContacts.length > 0) {
        addEmail(filteredContacts[highlightIdx].email);
      }
      return;
    }
    if (e.key === ',' || e.key === ';' || e.key === '，' || e.key === '；') {
      if (draft.trim()) {
        e.preventDefault();
        commitDraftTokens(draft);
      }
      return;
    }
    if (e.key === 'Backspace' && !draft && values.length > 0) {
      removeAt(values[values.length - 1]);
      return;
    }
    if (e.key === 'Escape') {
      setDropdownOpen(false);
    }
  };

  return (
    <div ref={wrapRef} className="relative flex-1">
      <div
        onClick={() => inputRef.current?.focus()}
        className={`flex min-h-[34px] flex-wrap items-center gap-1.5 rounded-lg border bg-transparent px-2 py-1 ${
          formatError
            ? 'border-rose-400 focus-within:border-rose-500 dark:border-rose-500/70'
            : 'border-slate-200/80 focus-within:border-brand-500 dark:border-slate-700'
        }`}
      >
        {values.map((email) => {
          const saved = contactMap.get(email.toLowerCase());
          return (
            <span
              key={email}
              className={`inline-flex max-w-full items-center gap-1 rounded-md border px-2 py-0.5 text-xs ${
                saved
                  ? 'border-blue-200 bg-blue-50 text-blue-800 dark:border-blue-500/30 dark:bg-blue-950/60 dark:text-blue-200'
                  : 'border-slate-200 bg-slate-100 text-slate-700 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200'
              }`}
            >
              <span className="max-w-[200px] truncate">
                {saved?.note ? `${saved.note} (${email})` : email}
              </span>
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  openNoteEditor(email);
                }}
                title={saved ? '编辑联系人备注' : '保存为常用联系人（可填备注）'}
                className={`rounded p-0.5 transition ${
                  saved
                    ? 'text-brand-600 hover:bg-blue-100 dark:text-blue-300 dark:hover:bg-blue-900/50'
                    : 'text-slate-400 hover:bg-slate-200 hover:text-brand-600 dark:hover:bg-slate-700'
                }`}
              >
                {saved ? (
                  <BookmarkCheck className="h-3 w-3" />
                ) : (
                  <Bookmark className="h-3 w-3" />
                )}
              </button>
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  removeAt(email);
                }}
                title="移除此收件人"
                className="rounded p-0.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600 dark:hover:bg-rose-950/40"
              >
                <X className="h-3 w-3" />
              </button>
            </span>
          );
        })}

        <input
          ref={inputRef}
          value={draft}
          onChange={(e) => {
            setDraft(e.target.value);
            if (formatError) setFormatError(null);
            setDropdownOpen(true);
          }}
          onFocus={() => setDropdownOpen(true)}
          onBlur={() => {
            // Auto-commit typed email when leaving input; warn if format is invalid
            const trimmed = draft.trim();
            if (trimmed) {
              commitDraftTokens(trimmed);
            }
          }}
          onKeyDown={handleKeyDown}
          placeholder={values.length === 0 ? placeholder : '继续添加…'}
          className="min-w-[140px] flex-1 bg-transparent py-0.5 text-xs outline-none placeholder:text-slate-400"
        />

        <div className="flex shrink-0 items-center gap-1">
          {draft.trim() && (
            <button
              type="button"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => commitDraftTokens(draft)}
              title="添加收件人"
              className="inline-flex items-center gap-0.5 rounded-md bg-brand-600/10 px-1.5 py-0.5 text-[11px] font-medium text-brand-700 hover:bg-brand-600 hover:text-white dark:bg-brand-500/20 dark:text-blue-200 dark:hover:bg-brand-600 dark:hover:text-white"
            >
              <Plus className="h-3 w-3" />
              添加
            </button>
          )}
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => setDropdownOpen((v) => !v)}
            title={`从已保存联系人中选择 (${contacts.length})`}
            className="rounded p-1 text-slate-400 hover:bg-slate-100 hover:text-brand-600 dark:hover:bg-slate-800 dark:hover:text-blue-300"
          >
            <BookUser className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {formatError && (
        <div className="mt-1 text-[11px] font-medium text-rose-500 dark:text-rose-400">
          {formatError}
        </div>
      )}

      {/* Inline note editor popover for saving a recipient */}
      {editingNoteEmail && (
        <div className="mt-1.5 flex items-center gap-1.5 rounded-lg border border-blue-200 bg-blue-50/80 px-2.5 py-1.5 text-xs dark:border-blue-500/30 dark:bg-blue-950/60">
          <span className="max-w-[160px] truncate font-mono text-[11px] text-slate-600 dark:text-slate-300">
            {editingNoteEmail}
          </span>
          <input
            autoFocus
            value={noteInput}
            onChange={(e) => setNoteInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                confirmSaveNote();
              } else if (e.key === 'Escape') {
                setEditingNoteEmail(null);
              }
            }}
            placeholder="备注名（可选，如：老板）"
            className="min-w-0 flex-1 rounded border border-slate-200 bg-white px-2 py-0.5 text-[11px] outline-none focus:border-brand-500 dark:border-slate-700 dark:bg-slate-900"
          />
          <button
            type="button"
            onClick={confirmSaveNote}
            className="rounded bg-brand-600 px-2 py-0.5 text-[11px] font-medium text-white hover:bg-brand-700"
          >
            保存
          </button>
          {contactMap.has(editingNoteEmail.toLowerCase()) && (
            <button
              type="button"
              onClick={() => {
                onDeleteContact(editingNoteEmail);
                setEditingNoteEmail(null);
                onToast(`已移除常用联系人：${editingNoteEmail}`);
              }}
              title="从常用联系人删除"
              className="rounded p-1 text-rose-500 hover:bg-rose-50 dark:hover:bg-rose-950/40"
            >
              <Trash2 className="h-3 w-3" />
            </button>
          )}
          <button
            type="button"
            onClick={() => setEditingNoteEmail(null)}
            className="rounded p-0.5 text-slate-400 hover:bg-slate-200 dark:hover:bg-slate-700"
          >
            <X className="h-3 w-3" />
          </button>
        </div>
      )}

      {/* Searchable saved contacts dropdown */}
      {dropdownOpen && (
        <div className="glass-pill absolute left-0 right-0 top-full z-30 mt-1 max-h-48 overflow-y-auto rounded-xl border border-slate-200 p-1 shadow-lg dark:border-slate-700">
          {filteredContacts.length === 0 ? (
            <div className="px-3 py-2 text-[11px] text-slate-400">
              {contacts.length === 0
                ? '暂无已保存联系人，添加邮箱后点击书签图标即可保存备注'
                : '未找到匹配的备注或邮箱'}
            </div>
          ) : (
            filteredContacts.map((c, idx) => (
              <div
                key={c.email}
                onMouseDown={(e) => {
                  e.preventDefault();
                  addEmail(c.email);
                }}
                onMouseEnter={() => setHighlightIdx(idx)}
                className={`flex cursor-pointer items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-xs transition ${
                  idx === highlightIdx
                    ? 'bg-blue-50 text-blue-900 dark:bg-blue-950/70 dark:text-blue-100'
                    : 'text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800'
                }`}
              >
                <div className="flex min-w-0 items-center gap-2">
                  <BookmarkCheck className="h-3.5 w-3.5 shrink-0 text-brand-500" />
                  <span className="truncate font-medium">
                    {c.note || c.email}
                  </span>
                  {c.note && (
                    <span className="truncate font-mono text-[11px] text-slate-400">
                      {c.email}
                    </span>
                  )}
                </div>
                <button
                  type="button"
                  onMouseDown={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    onDeleteContact(c.email);
                    onToast(`已移除常用联系人：${c.email}`);
                  }}
                  title="删除此保存联系人"
                  className="shrink-0 rounded p-0.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600 dark:hover:bg-rose-950/40"
                >
                  <Trash2 className="h-3 w-3" />
                </button>
              </div>
            ))
          )}
        </div>
      )}
    </div>
  );
};
