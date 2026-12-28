import React, { useEffect, useMemo, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronRight,
  Clock,
  Copy,
  Download,
  Forward,
  Paperclip,
  Reply,
  ReplyAll,
  ShieldAlert,
  ShieldCheck,
  Star,
  Trash2,
} from 'lucide-react';
import type { MessageDetail } from '../types';
import {
  copyText,
  daemonCall,
  formatBytes,
  openLocalFile,
  pickFolder,
  revealInExplorer,
} from '../api';

interface Props {
  messages: MessageDetail[];
  isDark: boolean;
  isTrashView?: boolean;
  onRequestTrashDelete?: (messageIds: string[], label: string) => void;
  onReply: (msg: MessageDetail, mode: 'reply' | 'replyAll' | 'forward') => void;
  onRefresh: () => void;
  onToast: (text: string) => void;
}

export const MessageView: React.FC<Props> = ({
  messages,
  isDark,
  isTrashView = false,
  onRequestTrashDelete,
  onReply,
  onRefresh,
  onToast,
}) => {
  const [allowOnceIds, setAllowOnceIds] = useState<Set<string>>(new Set());
  const [expandedIds, setExpandedIds] = useState<Set<string>>(new Set());
  const [copiedOtp, setCopiedOtp] = useState<string | null>(null);

  const isSingle = messages.length === 1;
  const primary = messages[0];

  useEffect(() => {
    if (messages.length === 0) {
      setExpandedIds(new Set());
    } else if (messages.length === 1) {
      setExpandedIds(new Set([messages[0].id]));
    } else {
      setExpandedIds(new Set([messages[0].id]));
    }
  }, [messages]);

  const toggleExpand = (id: string) => {
    setExpandedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
  };

  const handleCopyOtp = async (code: string) => {
    await copyText(code);
    setCopiedOtp(code);
    onToast(`已复制验证码：${code}`);
    setTimeout(() => setCopiedOtp(null), 1800);
  };

  const handleTrustSender = async (fromAddr: string) => {
    try {
      await daemonCall('sender.trust', {
        match_type: 'email',
        match_value: fromAddr,
        trust: true,
      });
      onToast(`已始终信任发件人：${fromAddr}`);
      onRefresh();
    } catch (e) {
      onToast(`操作失败：${String(e)}`);
    }
  };

  const handleToggleStar = async (msg: MessageDetail) => {
    try {
      await daemonCall('message.toggle_star', {
        message_ids: [msg.id],
        value: !msg.is_starred,
      });
      onRefresh();
    } catch (e) {
      onToast(`操作失败：${String(e)}`);
    }
  };

  const handleToggleSetAside = async (msg: MessageDetail) => {
    try {
      await daemonCall('message.set_aside', {
        message_id: msg.id,
        is_set_aside: !msg.is_set_aside,
        note: msg.set_aside_note ?? null,
      });
      onToast(msg.is_set_aside ? '已从「稍后处理」移出' : '已加入「稍后处理」待办');
      onRefresh();
    } catch (e) {
      onToast(`操作失败：${String(e)}`);
    }
  };

  const handleDelete = async (msg: MessageDetail) => {
    try {
      if (isTrashView) {
        if (onRequestTrashDelete) {
          onRequestTrashDelete([msg.id], `「${msg.subject || '(无主题)'}」`);
          return;
        }
        const ok = window.confirm('确定要彻底删除这封邮件吗？此操作无法撤销。');
        if (!ok) return;
      }
      await daemonCall('message.delete', {
        message_ids: [msg.id],
        permanent: isTrashView,
      });
      onToast(isTrashView ? '已彻底删除该邮件' : '已移至已删除');
      onRefresh();
    } catch (e) {
      onToast(`操作失败：${String(e)}`);
    }
  };

  const handleDownloadAttachment = async (attId: string) => {
    try {
      const res = await daemonCall<{ local_path: string }>('sync.download_attachment', {
        attachment_id: attId,
      });
      await openLocalFile(res.local_path);
    } catch (e) {
      onToast(`下载附件失败：${String(e)}`);
    }
  };

  const handleExportEml = async (msg: MessageDetail) => {
    try {
      const targetDir = await pickFolder('选择导出 .eml 邮件的保存目录');
      if (!targetDir) return;
      const res = await daemonCall<{ exported_count: number; output_paths: string[] }>(
        'export.eml',
        {
          message_ids: [msg.id],
          target_dir: targetDir,
          as_zip: false,
        }
      );
      const firstPath = res.output_paths[0];
      if (firstPath) {
        onToast(`已导出到：${firstPath}`);
        await revealInExplorer(firstPath);
      } else {
        onToast(`已导出 ${res.exported_count} 封邮件 (.eml)`);
      }
    } catch (e) {
      onToast(`导出失败：${String(e)}`);
    }
  };

  if (!primary) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 text-slate-400">
        <div className="rounded-2xl border border-slate-200/70 bg-slate-50/70 p-4 dark:border-slate-800 dark:bg-slate-900/50">
          <ShieldCheck className="h-8 w-8 text-brand-500" />
        </div>
        <div className="text-sm font-medium text-slate-600 dark:text-slate-300">
          选择一封邮件开始阅读
        </div>
        <div className="text-xs text-slate-400">
          所有外链追踪像素默认拦截 · 快捷键 J/K 切换 · L 稍后处理
        </div>
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col">
      {/* Sticky Reading Header */}
      <div className="flex items-start justify-between gap-4 border-b border-slate-200/70 px-6 py-4 dark:border-white/[0.07]">
        <div className="min-w-0">
          <h1 className="truncate text-lg font-semibold tracking-tight text-slate-900 dark:text-slate-100">
            {primary.subject || '(无主题)'}
          </h1>
          <div className="mt-1 flex flex-wrap items-center gap-2 text-xs text-slate-500 dark:text-slate-400">
            <span>{messages.length > 1 ? `${messages.length} 封往来会话` : '单封邮件'}</span>
            {primary.otp_code && (
              <button
                onClick={() => handleCopyOtp(primary.otp_code!)}
                className="inline-flex items-center gap-1.5 rounded-full bg-brand-50 px-2.5 py-0.5 font-mono text-xs font-semibold text-brand-700 transition hover:bg-brand-100 dark:bg-brand-600/20 dark:text-blue-300"
                title="点击一键复制验证码"
              >
                <span>验证码 {primary.otp_code}</span>
                {copiedOtp === primary.otp_code ? (
                  <Check className="h-3.5 w-3.5 text-emerald-500" />
                ) : (
                  <Copy className="h-3.5 w-3.5" />
                )}
              </button>
            )}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-1">
          <ActionBtn onClick={() => onReply(primary, 'reply')} title="回复 (R)">
            <Reply className="h-4 w-4" />
          </ActionBtn>
          <ActionBtn onClick={() => onReply(primary, 'replyAll')} title="全部回复 (A)">
            <ReplyAll className="h-4 w-4" />
          </ActionBtn>
          <ActionBtn onClick={() => onReply(primary, 'forward')} title="转发 (F)">
            <Forward className="h-4 w-4" />
          </ActionBtn>
          <ActionBtn
            onClick={() => handleToggleSetAside(primary)}
            active={primary.is_set_aside}
            title="稍后处理 (L)"
          >
            <Clock className="h-4 w-4" />
          </ActionBtn>
          <ActionBtn
            onClick={() => handleToggleStar(primary)}
            active={primary.is_starred}
            title="星标 (S)"
          >
            <Star className={`h-4 w-4 ${primary.is_starred ? 'fill-amber-400 text-amber-400' : ''}`} />
          </ActionBtn>
          <ActionBtn onClick={() => handleExportEml(primary)} title="导出 .eml">
            <Download className="h-4 w-4" />
          </ActionBtn>
          <ActionBtn onClick={() => handleDelete(primary)} title={isTrashView ? '彻底删除 (Delete)' : '删除 (Delete)'} danger>
            <Trash2 className="h-4 w-4" />
          </ActionBtn>
        </div>
      </div>

      {/* Conversation Stack */}
      <div
        className={`flex-1 space-y-3 overflow-y-auto px-6 py-5 ${
          isSingle ? 'flex flex-col' : ''
        }`}
      >
        {messages.map((msg) => {
          const allowOnce = allowOnceIds.has(msg.id);
          const expanded = isSingle || expandedIds.has(msg.id);
          return (
            <EmailCard
              key={msg.id}
              msg={msg}
              isDark={isDark}
              isSingle={isSingle}
              expanded={expanded}
              onToggleExpand={() => toggleExpand(msg.id)}
              allowOnce={allowOnce}
              onLoadImagesOnce={() =>
                setAllowOnceIds((prev) => new Set(prev).add(msg.id))
              }
              onTrustSender={() => handleTrustSender(msg.from_addr)}
              onDownloadAttachment={handleDownloadAttachment}
            />
          );
        })}
      </div>
    </div>
  );
};

const EmailCard: React.FC<{
  msg: MessageDetail;
  isDark: boolean;
  isSingle: boolean;
  expanded: boolean;
  onToggleExpand: () => void;
  allowOnce: boolean;
  onLoadImagesOnce: () => void;
  onTrustSender: () => void;
  onDownloadAttachment: (id: string) => void;
}> = ({
  msg,
  isDark,
  isSingle,
  expanded,
  onToggleExpand,
  allowOnce,
  onLoadImagesOnce,
  onTrustSender,
  onDownloadAttachment,
}) => {
  const hasBlockedImages = msg.html_sanitized.includes('data-blocked-src=');
  const hasBlockedTrackers = msg.html_sanitized.includes('data-blocked-tracker=');

  const srcDoc = useMemo(() => {
    const html = allowOnce
      ? msg.html_sanitized.replace(/data-blocked-src=/g, 'src=')
      : msg.html_sanitized;
    const csp = allowOnce
      ? "default-src 'none'; img-src https: http: data: cid: blob:; style-src 'unsafe-inline';"
      : "default-src 'none'; img-src data: cid: blob:; style-src 'unsafe-inline';";
    const bg = isDark ? '#1a1a1e' : '#ffffff';
    const fg = isDark ? '#e5e7eb' : '#1e293b';
    const heading = isDark ? '#f8fafc' : '#0f172a';
    const link = isDark ? '#60a5fa' : '#2563eb';
    const codeBg = isDark ? 'rgba(255,255,255,0.08)' : '#f1f5f9';
    const quoteBorder = isDark ? '#3f3f46' : '#cbd5e1';
    const quoteFg = isDark ? '#a1a1aa' : '#64748b';
    return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${csp}"><style>body{margin:0;padding:14px 6px;background:${bg};color:${fg};font-family:'Segoe UI Variable Text','Microsoft YaHei UI',system-ui,sans-serif;font-size:14px;line-height:1.7;word-break:break-word;}h1,h2,h3,h4{color:${heading};}img{max-width:100%;height:auto;}img[data-blocked-tracker]{display:none !important;}a{color:${link};}code{background:${codeBg};padding:2px 6px;border-radius:6px;font-family:ui-monospace,monospace;font-size:12px;}pre{white-space:pre-wrap;background:${codeBg};padding:10px;border-radius:8px;}blockquote{margin:8px 0;padding-left:12px;border-left:3px solid ${quoteBorder};color:${quoteFg};}</style></head><body>${html || `<pre>${msg.text_plain}</pre>`}</body></html>`;
  }, [msg.html_sanitized, msg.text_plain, allowOnce, isDark]);

  const dateText = new Date(msg.sent_at * 1000).toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });

  const nonInlineAttachments = msg.attachments.filter((a) => !a.is_inline);

  return (
    <div
      className={`flex shrink-0 flex-col overflow-hidden rounded-2xl border border-slate-200/70 bg-white shadow-sm dark:border-white/[0.07] dark:bg-[#1a1a1e] ${
        isSingle ? 'min-h-0 flex-1 shrink' : ''
      }`}
    >
      {/* Sender Row */}
      <div
        onClick={!isSingle ? onToggleExpand : undefined}
        className={`flex items-center justify-between gap-3 px-4 py-3 ${
          expanded ? 'border-b border-slate-100 dark:border-slate-800/80' : ''
        } ${!isSingle ? 'cursor-pointer select-none transition hover:bg-slate-50/80 dark:hover:bg-white/[0.03]' : ''}`}
      >
        <div className="flex min-w-0 items-center gap-3">
          {!isSingle && (
            <span className="shrink-0 text-slate-400">
              {expanded ? (
                <ChevronDown className="h-4 w-4" />
              ) : (
                <ChevronRight className="h-4 w-4" />
              )}
            </span>
          )}
          <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-brand-100 text-xs font-semibold text-brand-700 dark:bg-brand-600/25 dark:text-blue-300">
            {(msg.from_name || msg.from_addr || '?')[0].toUpperCase()}
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <span className="truncate text-sm font-semibold text-slate-900 dark:text-slate-100">
                {msg.subject || '(无主题)'}
              </span>
              {!expanded && msg.attachments.length > 0 && (
                <Paperclip className="h-3 w-3 shrink-0 text-slate-400" />
              )}
            </div>
            <div className="truncate text-xs text-slate-500 dark:text-slate-400">
              {msg.from_name || msg.from_addr} &lt;{msg.from_addr}&gt;
            </div>
          </div>
        </div>
        <div className="shrink-0 text-xs text-slate-400">{dateText}</div>
      </div>

      {expanded && (
        <>
          {/* Privacy Anti-Tracking Banner */}
          {(hasBlockedImages || hasBlockedTrackers) && !msg.sender_trusted && !allowOnce && (
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-amber-200/70 bg-amber-50/90 px-4 py-2 text-xs text-amber-800 dark:border-amber-900/40 dark:bg-amber-950/40 dark:text-amber-200">
              <div className="flex items-center gap-2">
                <ShieldAlert className="h-4 w-4 shrink-0" />
                <span>
                  {hasBlockedImages && hasBlockedTrackers
                    ? '已拦截远程图片与潜在追踪像素，零外网静默请求'
                    : hasBlockedTrackers
                      ? '已拦截 1 个追踪像素（出于隐私保护，加载图片不会放行追踪器）'
                      : '已拦截远程图片，零外网静默请求'}
                </span>
              </div>
              {hasBlockedImages && (
                <div className="flex items-center gap-2">
                  <button
                    onClick={onLoadImagesOnce}
                    className="rounded-md bg-white px-2.5 py-1 font-medium text-amber-800 shadow-sm ring-1 ring-amber-300/70 hover:bg-amber-100 dark:bg-amber-900/40 dark:text-amber-100"
                  >
                    加载本次图片
                  </button>
                  <button
                    onClick={onTrustSender}
                    className="rounded-md px-2 py-1 font-medium text-amber-700 hover:underline dark:text-amber-300"
                  >
                    始终信任此发件人
                  </button>
                </div>
              )}
            </div>
          )}

          {/* Sandboxed Email Body */}
          <div
            className={`flex flex-col px-3 ${isDark ? 'bg-[#1a1a1e]' : 'bg-white'} ${
              isSingle ? 'min-h-0 flex-1' : ''
            }`}
          >
            <iframe
              title={`mail-${msg.id}`}
              sandbox="allow-popups allow-popups-to-escape-sandbox"
              srcDoc={srcDoc}
              className={
                isSingle
                  ? 'h-full min-h-[420px] w-full flex-1 border-0'
                  : 'h-[min(68vh,720px)] min-h-[380px] w-full border-0'
              }
            />
          </div>

          {/* On-demand Attachments Bar */}
          {nonInlineAttachments.length > 0 && (
            <div className="flex flex-wrap gap-2 border-t border-slate-100 bg-slate-50/60 px-4 py-3 dark:border-slate-800 dark:bg-slate-900">
              {nonInlineAttachments.map((att) => (
                <button
                  key={att.id}
                  onClick={() => onDownloadAttachment(att.id)}
                  className="inline-flex items-center gap-2 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-xs text-slate-700 transition hover:border-brand-400 hover:text-brand-700 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
                >
                  <Paperclip className="h-3.5 w-3.5 text-slate-400" />
                  <span className="max-w-[180px] truncate font-medium">{att.filename}</span>
                  <span className="text-slate-400">{formatBytes(att.size_bytes)}</span>
                </button>
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
};

const ActionBtn: React.FC<{
  onClick: () => void;
  title: string;
  active?: boolean;
  danger?: boolean;
  children: React.ReactNode;
}> = ({ onClick, title, active, danger, children }) => (
  <button
    onClick={onClick}
    title={title}
    className={`rounded-lg p-2 transition ${
      danger
        ? 'text-slate-500 hover:bg-rose-50 hover:text-rose-600 dark:hover:bg-rose-950/40'
        : active
          ? 'bg-brand-50 text-brand-600 dark:bg-brand-600/20 dark:text-blue-300'
          : 'text-slate-500 hover:bg-slate-100 hover:text-slate-900 dark:text-slate-400 dark:hover:bg-slate-800 dark:hover:text-slate-100'
    }`}
  >
    {children}
  </button>
);
