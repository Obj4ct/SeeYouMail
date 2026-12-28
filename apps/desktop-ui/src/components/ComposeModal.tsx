import React, { useEffect, useState } from 'react';
import { Send, X } from 'lucide-react';
import type { AccountSummary, MessageDetail } from '../types';
import { daemonCall } from '../api';

interface Props {
  open: boolean;
  accounts: AccountSummary[];
  replyTo?: MessageDetail | null;
  mode?: 'new' | 'reply' | 'replyAll' | 'forward';
  onClose: () => void;
  onEnqueued: (outboxId: string, undoSecs: number) => void;
  onToast: (text: string) => void;
}

export const ComposeModal: React.FC<Props> = ({
  open,
  accounts,
  replyTo,
  mode = 'new',
  onClose,
  onEnqueued,
  onToast,
}) => {
  const [accountId, setAccountId] = useState('');
  const [to, setTo] = useState('');
  const [cc, setCc] = useState('');
  const [subject, setSubject] = useState('');
  const [body, setBody] = useState('');
  const [sending, setSending] = useState(false);

  useEffect(() => {
    if (!open) return;
    const defaultAcc = accounts.find((a) => a.enabled)?.id ?? accounts[0]?.id ?? '';
    setAccountId(replyTo?.account_id || defaultAcc);

    if (replyTo && mode === 'reply') {
      setTo(replyTo.from_addr);
      setCc('');
      setSubject(replyTo.subject.startsWith('Re:') ? replyTo.subject : `Re: ${replyTo.subject}`);
      setBody(`\n\n--- 原邮件 (${replyTo.from_name || replyTo.from_addr}) ---\n${replyTo.text_plain.slice(0, 1000)}`);
    } else if (replyTo && mode === 'forward') {
      setTo('');
      setCc('');
      setSubject(replyTo.subject.startsWith('Fwd:') ? replyTo.subject : `Fwd: ${replyTo.subject}`);
      setBody(`\n\n--- 转发邮件 (${replyTo.from_name || replyTo.from_addr}) ---\n${replyTo.text_plain.slice(0, 1500)}`);
    } else {
      setTo('');
      setCc('');
      setSubject('');
      setBody('');
    }
  }, [open, replyTo, mode, accounts]);

  if (!open) return null;

  const parseList = (raw: string) =>
    raw
      .split(/[,;，；\s]+/)
      .map((s) => s.trim())
      .filter(Boolean);

  const handleSaveDraft = async () => {
    if (!accountId) return;
    try {
      await daemonCall('draft.save', {
        account_id: accountId,
        to: parseList(to),
        cc: parseList(cc),
        bcc: [],
        subject,
        html_body: `<p>${body.replace(/\n/g, '<br/>')}</p>`,
        text_body: body,
        in_reply_to: replyTo?.message_id_hdr ?? null,
        references: replyTo?.references_hdr ?? null,
        attachments: [],
      });
      onToast('已保存到草稿箱');
    } catch (e) {
      onToast(`保存草稿失败：${String(e)}`);
    }
  };

  const handleSend = async () => {
    const recipients = parseList(to);
    if (!accountId) {
      onToast('请先添加一个可用邮箱账号');
      return;
    }
    if (recipients.length === 0) {
      onToast('请填写收件人邮箱地址');
      return;
    }
    setSending(true);
    try {
      const res = await daemonCall<{ outbox_id: string; undo_secs: number }>('outbox.enqueue', {
        account_id: accountId,
        draft_id: null,
        to: recipients,
        cc: parseList(cc),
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
        attachments: [],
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
          <button onClick={onClose} className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800">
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
          <div className="flex items-center gap-3">
            <span className="w-14 text-xs text-slate-400">收件人</span>
            <input
              value={to}
              onChange={(e) => setTo(e.target.value)}
              placeholder="name@example.com，多个用逗号分隔"
              className="flex-1 rounded-lg border border-transparent bg-transparent px-2 py-1 text-sm outline-none focus:border-slate-200 dark:focus:border-slate-700"
            />
          </div>
          <div className="flex items-center gap-3">
            <span className="w-14 text-xs text-slate-400">抄送</span>
            <input
              value={cc}
              onChange={(e) => setCc(e.target.value)}
              placeholder="可选"
              className="flex-1 rounded-lg border border-transparent bg-transparent px-2 py-1 text-sm outline-none focus:border-slate-200 dark:focus:border-slate-700"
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

        <div className="flex items-center justify-between border-t border-slate-200 px-5 py-3 dark:border-slate-800">
          <button
            onClick={handleSaveDraft}
            className="rounded-lg px-3 py-1.5 text-xs font-medium text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-800"
          >
            存为草稿
          </button>
          <div className="flex items-center gap-2">
            <button
              onClick={onClose}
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
    </div>
  );
};
