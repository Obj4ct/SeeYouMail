import React, { useEffect, useRef, useState } from 'react';
import { AlertTriangle, FileEdit, Paperclip, Send, X } from 'lucide-react';
import type { AccountSummary, MessageDetail } from '../types';
import { daemonCall, formatBytes, pickFiles, type PickedFile } from '../api';
import {
  loadSavedContacts,
  RecipientInput,
  saveSavedContacts,
  type SavedContact,
} from './RecipientInput';

const SMTP_SOFT_LIMIT_BYTES = 25 * 1024 * 1024; // 25 MiB raw (~33 MiB after Base64)

interface Props {
  open: boolean;
  accounts: AccountSummary[];
  replyTo?: MessageDetail | null;
  mode?: 'new' | 'reply' | 'replyAll' | 'forward';
  initialTo?: string[];
  savedContacts?: SavedContact[];
  onSaveContact?: (email: string, note: string) => void;
  onDeleteContact?: (email: string) => void;
  syncDraftsRemote?: boolean;
  onToggleSyncDraftsRemote?: (value: boolean) => void;
  onClose: () => void;
  onEnqueued: (outboxId: string, undoSecs: number) => void;
  onToast: (text: string) => void;
}

export const ComposeModal: React.FC<Props> = ({
  open,
  accounts,
  replyTo,
  mode = 'new',
  initialTo,
  savedContacts: externalContacts,
  onSaveContact: externalSaveContact,
  onDeleteContact: externalDeleteContact,
  syncDraftsRemote = false,
  onToggleSyncDraftsRemote,
  onClose,
  onEnqueued,
  onToast,
}) => {
  const [accountId, setAccountId] = useState('');
  const [toList, setToList] = useState<string[]>([]);
  const [ccList, setCcList] = useState<string[]>([]);
  const [localContacts, setLocalContacts] = useState<SavedContact[]>(() => loadSavedContacts());
  const [subject, setSubject] = useState('');
  const [body, setBody] = useState('');
  const [attachments, setAttachments] = useState<PickedFile[]>([]);
  const [draftPromptOpen, setDraftPromptOpen] = useState(false);
  const [closePromptOpen, setClosePromptOpen] = useState(false);
  const [savingDraft, setSavingDraft] = useState(false);
  const [autoSaveContacts, setAutoSaveContacts] = useState<boolean>(() => {
    const raw = localStorage.getItem('seeyoumail.autoSaveContacts');
    return raw === null ? true : raw === 'true';
  });
  const [sending, setSending] = useState(false);

  const savedContacts = externalContacts ?? localContacts;
  const prevOpenRef = useRef(false);
  const initialSnapshotRef = useRef({ to: '', cc: '', subject: '', body: '' });

  useEffect(() => {
    const justOpened = open && !prevOpenRef.current;
    prevOpenRef.current = open;
    if (!justOpened) return;

    if (!externalContacts) {
      setLocalContacts(loadSavedContacts());
    }
    setDraftPromptOpen(false);
    setClosePromptOpen(false);
    const defaultAcc = accounts.find((a) => a.enabled)?.id ?? accounts[0]?.id ?? '';
    setAccountId(replyTo?.account_id || defaultAcc);

    let initTo: string[] = [];
    let initCc: string[] = [];
    let initSubject = '';
    let initBody = '';
    if (replyTo && (mode === 'reply' || mode === 'replyAll')) {
      initTo = replyTo.from_addr ? [replyTo.from_addr] : [];
      initSubject = replyTo.subject.startsWith('Re:') ? replyTo.subject : `Re: ${replyTo.subject}`;
      initBody = `\n\n--- 原邮件 (${replyTo.from_name || replyTo.from_addr}) ---\n${replyTo.text_plain.slice(0, 1000)}`;
    } else if (replyTo && mode === 'forward') {
      initSubject = replyTo.subject.startsWith('Fwd:') ? replyTo.subject : `Fwd: ${replyTo.subject}`;
      initBody = `\n\n--- 转发邮件 (${replyTo.from_name || replyTo.from_addr}) ---\n${replyTo.text_plain.slice(0, 1500)}`;
    } else {
      initTo = initialTo && initialTo.length > 0 ? [...initialTo] : [];
    }
    setToList(initTo);
    setCcList(initCc);
    setSubject(initSubject);
    setBody(initBody);
    setAttachments([]);
    initialSnapshotRef.current = {
      to: initTo.join(','),
      cc: initCc.join(','),
      subject: initSubject,
      body: initBody,
    };
    // Only reset form state on modal open transition; never wipe user input when accounts refresh in background
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, replyTo, mode, initialTo]);

  useEffect(() => {
    if (!open || accountId || accounts.length === 0) return;
    const defaultAcc = accounts.find((a) => a.enabled)?.id ?? accounts[0]?.id ?? '';
    if (defaultAcc) setAccountId(defaultAcc);
  }, [open, accountId, accounts]);

  const handleSaveContact = (email: string, note: string) => {
    if (externalSaveContact) {
      externalSaveContact(email, note);
      return;
    }
    const cleanEmail = email.trim();
    if (!cleanEmail) return;
    setLocalContacts((prev) => {
      const next = prev.filter((c) => c.email.toLowerCase() !== cleanEmail.toLowerCase());
      next.unshift({ email: cleanEmail, note: note.trim(), updatedAt: Date.now() });
      saveSavedContacts(next);
      return next;
    });
  };

  const handleDeleteContact = (email: string) => {
    if (externalDeleteContact) {
      externalDeleteContact(email);
      return;
    }
    setLocalContacts((prev) => {
      const next = prev.filter((c) => c.email.toLowerCase() !== email.toLowerCase());
      saveSavedContacts(next);
      return next;
    });
  };

  if (!open) return null;

  const totalAttBytes = attachments.reduce((sum, a) => sum + a.size_bytes, 0);
  const exceedsLimit = totalAttBytes > SMTP_SOFT_LIMIT_BYTES;

  const handlePickAttachments = async () => {
    try {
      const files = await pickFiles();
      if (files.length === 0) return;
      setAttachments((prev) => {
        const existing = new Set(prev.map((x) => x.path));
        return [...prev, ...files.filter((f) => !existing.has(f.path))];
      });
    } catch (e) {
      onToast(`选择附件失败：${String(e)}`);
    }
  };

  const handleRemoveAttachment = (path: string) => {
    setAttachments((prev) => prev.filter((a) => a.path !== path));
  };

  const hasUnsavedChanges =
    toList.join(',') !== initialSnapshotRef.current.to ||
    ccList.join(',') !== initialSnapshotRef.current.cc ||
    subject !== initialSnapshotRef.current.subject ||
    body !== initialSnapshotRef.current.body ||
    attachments.length > 0;

  const hasAnyContent =
    toList.length > 0 ||
    ccList.length > 0 ||
    subject.trim().length > 0 ||
    body.trim().length > 0 ||
    attachments.length > 0;

  const handleRequestClose = () => {
    if (hasUnsavedChanges && hasAnyContent) {
      setClosePromptOpen(true);
    } else {
      onClose();
    }
  };

  const handleSaveDraft = async (syncRemote: boolean, closeAfter = false) => {
    if (!accountId) {
      onToast('请先添加一个可用邮箱账号');
      return;
    }
    setSavingDraft(true);
    try {
      await daemonCall('draft.save', {
        account_id: accountId,
        to: toList,
        cc: ccList,
        bcc: [],
        subject,
        html_body: `<p>${body.replace(/\n/g, '<br/>')}</p>`,
        text_body: body,
        in_reply_to: replyTo?.message_id_hdr ?? null,
        references: replyTo?.references_hdr ?? null,
        attachments: attachments.map((a) => ({
          filename: a.filename,
          mime_type: a.mime_type,
          path: a.path,
          content_id: null,
          is_inline: false,
        })),
        sync_remote: syncRemote,
      });
      onToggleSyncDraftsRemote?.(syncRemote);
      initialSnapshotRef.current = {
        to: toList.join(','),
        cc: ccList.join(','),
        subject,
        body,
      };
      setDraftPromptOpen(false);
      setClosePromptOpen(false);
      onToast(syncRemote ? '已保存草稿并同步到远端' : '已保存到本地草稿箱');
      if (closeAfter) {
        onClose();
      }
    } catch (e) {
      onToast(`保存草稿失败：${String(e)}`);
    } finally {
      setSavingDraft(false);
    }
  };

  const handleSend = async () => {
    const recipients = toList;
    if (!accountId) {
      onToast('请先添加一个可用邮箱账号');
      return;
    }
    if (recipients.length === 0) {
      onToast('请添加至少一个收件人邮箱地址');
      return;
    }
    if (autoSaveContacts) {
      const existing = new Set(savedContacts.map((c) => c.email.toLowerCase()));
      for (const addr of [...recipients, ...ccList]) {
        const clean = addr.trim();
        if (clean.includes('@') && !existing.has(clean.toLowerCase())) {
          existing.add(clean.toLowerCase());
          handleSaveContact(clean, '');
        }
      }
    }
    setSending(true);
    try {
      const res = await daemonCall<{ outbox_id: string; undo_secs: number }>('outbox.enqueue', {
        account_id: accountId,
        draft_id: null,
        to: recipients,
        cc: ccList,
        bcc: [],
        subject: subject || '(无主题)',
        html_body: `<div style="font-family:system-ui,'Microsoft YaHei UI',sans-serif;line-height:1.6;">${body
          .replace(/&/g, '&amp;')
          .replace(/</g, '&lt;')
          .replace(/>/g, '&gt;')
          .replace(/\n/g, '<br/>')}</div>`,
        text_body: body,
        in_reply_to: replyTo?.message_id_hdr ?? null,
        references: replyTo?.references_hdr ?? null,
        attachments: attachments.map((a) => ({
          filename: a.filename,
          mime_type: a.mime_type,
          path: a.path,
          content_id: null,
          is_inline: false,
        })),
      });
      onEnqueued(res.outbox_id, res.undo_secs);
      onClose();
    } catch (e) {
      onToast(`入队发信失败：${String(e)}`);
    } finally {
      setSending(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-sm">
      <div className="flex h-[560px] w-full max-w-2xl flex-col overflow-hidden rounded-2xl glass-modal">
        <div className="flex items-center justify-between border-b border-slate-200 px-5 py-3.5 dark:border-slate-800">
          <div className="text-sm font-semibold">
            {mode === 'forward' ? '转发邮件' : mode === 'reply' ? '回复邮件' : '写新邮件'}
          </div>
          <button
            onClick={handleRequestClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-2 border-b border-slate-200/70 px-5 py-3 text-sm dark:border-slate-800">
          <div className="flex items-center gap-3">
            <span className="w-14 text-xs text-slate-400">发件人</span>
            <select
              value={accountId}
              onChange={(e) => setAccountId(e.target.value)}
              className="flex-1 rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1.5 text-xs outline-none focus:border-brand-500 dark:border-slate-700 dark:bg-slate-800"
            >
              {accounts.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.display_name} &lt;{a.email}&gt;
                </option>
              ))}
            </select>
          </div>
          <div className="flex items-start gap-3">
            <span className="mt-2 w-14 shrink-0 text-xs text-slate-400">收件人</span>
            <RecipientInput
              values={toList}
              onChange={setToList}
              contacts={savedContacts}
              onSaveContact={handleSaveContact}
              onDeleteContact={handleDeleteContact}
              autoSaveNew={autoSaveContacts}
              placeholder="输入邮箱或搜索备注，回车 / + 添加"
              onToast={onToast}
            />
          </div>
          <div className="flex items-start gap-3">
            <span className="mt-2 w-14 shrink-0 text-xs text-slate-400">抄送</span>
            <RecipientInput
              values={ccList}
              onChange={setCcList}
              contacts={savedContacts}
              onSaveContact={handleSaveContact}
              onDeleteContact={handleDeleteContact}
              autoSaveNew={autoSaveContacts}
              placeholder="可选：输入邮箱或搜索备注"
              onToast={onToast}
            />
          </div>
          <div className="flex items-center gap-3">
            <span className="w-14 text-xs text-slate-400">主题</span>
            <input
              value={subject}
              onChange={(e) => setSubject(e.target.value)}
              placeholder="邮件主题"
              className="flex-1 rounded-lg border border-transparent bg-transparent px-2 py-1 text-sm font-medium outline-none focus:border-slate-200 dark:focus:border-slate-700"
            />
          </div>
        </div>

        <textarea
          value={body}
          onChange={(e) => setBody(e.target.value)}
          placeholder="在这里输入正文内容…（发送后支持 5 秒内一键撤回）"
          className="flex-1 resize-none bg-transparent px-5 py-4 text-sm leading-relaxed outline-none"
        />

        {(attachments.length > 0 || exceedsLimit) && (
          <div className="border-t border-slate-200/70 bg-slate-50/70 px-5 py-2.5 dark:border-slate-800 dark:bg-slate-900/50">
            <div className="flex flex-wrap gap-1.5">
              {attachments.map((att) => (
                <div
                  key={att.path}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white px-2.5 py-1 text-xs dark:border-slate-700 dark:bg-slate-800"
                >
                  <Paperclip className="h-3 w-3 text-slate-400" />
                  <span className="max-w-[160px] truncate font-medium">{att.filename}</span>
                  <span className="text-[10px] text-slate-400">{formatBytes(att.size_bytes)}</span>
                  <button
                    onClick={() => handleRemoveAttachment(att.path)}
                    className="rounded p-0.5 text-slate-400 hover:bg-rose-50 hover:text-rose-500"
                  >
                    <X className="h-3 w-3" />
                  </button>
                </div>
              ))}
            </div>
            <div className="mt-1.5 flex items-center gap-2 text-[11px] text-slate-500">
              <span>共 {attachments.length} 个附件 · 总大小 {formatBytes(totalAttBytes)}</span>
              {exceedsLimit && (
                <span className="inline-flex items-center gap-1 font-medium text-amber-600 dark:text-amber-400">
                  <AlertTriangle className="h-3 w-3" />
                  已超过常见邮局 25 MB 限制，可能被服务器拒收
                </span>
              )}
            </div>
          </div>
        )}

        <div className="flex items-center justify-between border-t border-slate-200 px-5 py-3 dark:border-slate-800">
          <div className="flex items-center gap-1.5">
            <button
              onClick={handlePickAttachments}
              className="inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-800"
            >
              <Paperclip className="h-3.5 w-3.5" />
              添加附件
            </button>
            <button
              onClick={() => setDraftPromptOpen(true)}
              className="rounded-lg px-2.5 py-1.5 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
            >
              存为草稿
            </button>
            <label
              className="ml-1 inline-flex cursor-pointer select-none items-center gap-1.5 rounded-lg px-2 py-1 text-[11px] text-slate-500 hover:bg-slate-100 dark:text-slate-400 dark:hover:bg-slate-800"
              title="勾选后，在写邮件界面添加的新收件人会自动同步到左侧「联系人」菜单"
            >
              <input
                type="checkbox"
                checked={autoSaveContacts}
                onChange={(e) => {
                  const next = e.target.checked;
                  setAutoSaveContacts(next);
                  localStorage.setItem('seeyoumail.autoSaveContacts', String(next));
                }}
                className="h-3.5 w-3.5 accent-brand-600"
              />
              <span>自动保存联系人</span>
            </label>
          </div>
          <div className="flex items-center gap-2">
            <button
              onClick={handleRequestClose}
              className="rounded-lg px-3.5 py-1.5 text-xs font-medium text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800"
            >
              取消
            </button>
            <button
              onClick={handleSend}
              disabled={sending}
              className="inline-flex items-center gap-1.5 rounded-lg bg-brand-600 px-4 py-1.5 text-xs font-semibold text-white shadow-sm transition hover:bg-brand-700 disabled:opacity-50"
            >
              <Send className="h-3.5 w-3.5" />
              {sending ? '正在入队…' : '发送'}
            </button>
          </div>
        </div>
      </div>

      {/* Save Draft choice dialog (local vs remote) */}
      {draftPromptOpen && (
        <div
          className="fixed inset-0 z-[70] flex items-center justify-center bg-slate-900/45 p-4 backdrop-blur-sm"
          onClick={() => {
            if (!savingDraft) setDraftPromptOpen(false);
          }}
        >
          <div
            className="w-full max-w-sm overflow-hidden rounded-2xl glass-modal p-5"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-start gap-3">
              <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-brand-600/10 text-brand-600 dark:bg-brand-500/20 dark:text-blue-400">
                <FileEdit className="h-4.5 w-4.5" />
              </div>
              <div className="min-w-0 flex-1">
                <h3 className="text-sm font-semibold text-slate-900 dark:text-slate-100">
                  保存草稿到哪里？
                </h3>
                <p className="mt-1 text-xs leading-relaxed text-slate-500 dark:text-slate-400">
                  请选择仅保存到本地草稿箱，或同时同步到远端邮箱服务器的草稿箱。
                </p>
              </div>
            </div>
            <div className="mt-4 flex flex-col gap-2">
              <button
                type="button"
                disabled={savingDraft}
                onClick={() => handleSaveDraft(true, false)}
                className="w-full rounded-xl bg-brand-600 px-3.5 py-2 text-xs font-semibold text-white transition hover:bg-brand-700 disabled:opacity-50"
              >
                同时保存到远端
              </button>
              <button
                type="button"
                disabled={savingDraft}
                onClick={() => handleSaveDraft(false, false)}
                className="w-full rounded-xl border border-slate-200 bg-white px-3.5 py-2 text-xs font-medium text-slate-700 transition hover:bg-slate-50 disabled:opacity-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
              >
                仅保存到本地
              </button>
              <button
                type="button"
                disabled={savingDraft}
                onClick={() => setDraftPromptOpen(false)}
                className="w-full rounded-xl px-3.5 py-1.5 text-xs text-slate-500 transition hover:bg-slate-100 disabled:opacity-50 dark:text-slate-400 dark:hover:bg-slate-800"
              >
                取消
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Unsaved changes prompt on closing compose window */}
      {closePromptOpen && (
        <div
          className="fixed inset-0 z-[70] flex items-center justify-center bg-slate-900/45 p-4 backdrop-blur-sm"
          onClick={() => {
            if (!savingDraft) setClosePromptOpen(false);
          }}
        >
          <div
            className="w-full max-w-sm overflow-hidden rounded-2xl glass-modal p-5"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-start gap-3">
              <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-amber-100 text-amber-600 dark:bg-amber-950/60 dark:text-amber-400">
                <FileEdit className="h-4.5 w-4.5" />
              </div>
              <div className="min-w-0 flex-1">
                <h3 className="text-sm font-semibold text-slate-900 dark:text-slate-100">
                  是否保存当前草稿？
                </h3>
                <p className="mt-1 text-xs leading-relaxed text-slate-500 dark:text-slate-400">
                  您有尚未发送的邮件内容。关闭前是否将其保存到草稿箱？
                </p>
              </div>
            </div>
            <div className="mt-4 flex flex-col gap-2">
              <button
                type="button"
                disabled={savingDraft}
                onClick={() => handleSaveDraft(false, true)}
                className="w-full rounded-xl bg-brand-600 px-3.5 py-2 text-xs font-semibold text-white transition hover:bg-brand-700 disabled:opacity-50"
              >
                保存至本地并关闭
              </button>
              <button
                type="button"
                disabled={savingDraft}
                onClick={() => handleSaveDraft(true, true)}
                className="w-full rounded-xl border border-brand-200 bg-brand-50 px-3.5 py-2 text-xs font-medium text-brand-700 transition hover:bg-brand-100 disabled:opacity-50 dark:border-brand-500/30 dark:bg-brand-500/15 dark:text-blue-200 dark:hover:bg-brand-500/25"
              >
                保存并同步远端后关闭
              </button>
              <button
                type="button"
                disabled={savingDraft}
                onClick={() => {
                  setClosePromptOpen(false);
                  onClose();
                }}
                className="w-full rounded-xl border border-rose-200 bg-white px-3.5 py-2 text-xs font-medium text-rose-600 transition hover:bg-rose-50 disabled:opacity-50 dark:border-rose-500/30 dark:bg-slate-800 dark:text-rose-400 dark:hover:bg-rose-950/40"
              >
                不保存，直接关闭
              </button>
              <button
                type="button"
                disabled={savingDraft}
                onClick={() => setClosePromptOpen(false)}
                className="w-full rounded-xl px-3.5 py-1.5 text-xs text-slate-500 transition hover:bg-slate-100 disabled:opacity-50 dark:text-slate-400 dark:hover:bg-slate-800"
              >
                继续编辑
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
