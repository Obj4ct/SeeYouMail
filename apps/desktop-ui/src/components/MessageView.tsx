import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronRight,
  Clock,
  Copy,
  Download,
  ExternalLink,
  Eye,
  FileText,
  Forward,
  Link2,
  Mail,
  MailOpen,
  Paperclip,
  RefreshCw,
  Reply,
  ReplyAll,
  ShieldAlert,
  ShieldCheck,
  Star,
  Trash2,
  X,
} from 'lucide-react';
import type { MessageDetail } from '../types';
import {
  copyText,
  daemonCall,
  formatBytes,
  openExternalUrl,
  openLocalFile,
  pickFolder,
  readPreviewFile,
  revealInExplorer,
} from '../api';

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function escapeAttr(text: string): string {
  return escapeHtml(text);
}

const URL_REGEX = /https?:\/\/[^\s<>"'，。；：、！？（）【】《》“”‘’]+/gi;

function trimTrailingUrlPunct(raw: string): { url: string; trailing: string } {
  let url = raw;
  let trailing = '';
  while (url.length > 0 && /[.,;:!?)\]}]/.test(url[url.length - 1])) {
    trailing = url[url.length - 1] + trailing;
    url = url.slice(0, -1);
  }
  return { url, trailing };
}

function linkifyPlainSegment(segment: string): string {
  return segment.replace(URL_REGEX, (match) => {
    const { url, trailing } = trimTrailingUrlPunct(match);
    if (!url || (!url.startsWith('http://') && !url.startsWith('https://'))) {
      return match;
    }
    const unescaped = url.replace(/&amp;/gi, '&');
    const safeHref = escapeAttr(unescaped);
    return `<a href="${safeHref}" target="_blank" rel="noopener noreferrer">${escapeHtml(unescaped)}</a>${trailing}`;
  });
}

/**
 * Convert bare http/https URLs outside of existing <a> tags into clickable hyperlinks.
 */
function linkifyEmailHtml(html: string): string {
  const parts = html.split(/(<[^>]+>)/g);
  let insideAnchor = false;
  return parts
    .map((part) => {
      if (part.startsWith('<')) {
        if (/^<a\b/i.test(part)) {
          insideAnchor = true;
          if (!/\btarget\s*=/i.test(part)) {
            return part.replace(/>$/, ' target="_blank" rel="noopener noreferrer">');
          }
        } else if (/^<\/a\s*>/i.test(part)) {
          insideAnchor = false;
        }
        return part;
      }
      if (insideAnchor) return part;
      return linkifyPlainSegment(part);
    })
    .join('');
}

function extractHttpLinks(html: string): string[] {
  const found = new Set<string>();
  const hrefRe = /<a\b[^>]*\bhref\s*=\s*(?:"(https?:\/\/[^"]+)"|'(https?:\/\/[^']+)')/gi;
  let m: RegExpExecArray | null;
  while ((m = hrefRe.exec(html)) !== null) {
    const raw = (m[1] || m[2] || '').replace(/&amp;/g, '&').trim();
    if (raw) found.add(raw);
    if (found.size >= 40) break;
  }
  return Array.from(found);
}

import type { ContextMenuItem } from './ContextMenu';

interface Props {
  messages: MessageDetail[];
  isDark: boolean;
  isTrashView?: boolean;
  onToggleRead?: (ids: string[], isRead: boolean) => void;
  onRequestTrashDelete?: (messageIds: string[], label: string) => void;
  onReply: (msg: MessageDetail, mode: 'reply' | 'replyAll' | 'forward') => void;
  onOpenContextMenu?: (x: number, y: number, items: ContextMenuItem[]) => void;
  onRefresh: () => void;
  onToast: (text: string) => void;
}

export const MessageView: React.FC<Props> = ({
  messages,
  isDark,
  isTrashView = false,
  onToggleRead,
  onRequestTrashDelete,
  onReply,
  onOpenContextMenu,
  onRefresh,
  onToast,
}) => {
  const [allowOnceIds, setAllowOnceIds] = useState<Set<string>>(new Set());
  const [expandedIds, setExpandedIds] = useState<Set<string>>(new Set());
  const [copiedOtp, setCopiedOtp] = useState<string | null>(null);
  const [pendingExternalUrl, setPendingExternalUrl] = useState<string | null>(null);
  const [pendingImageAction, setPendingImageAction] = useState<{
    mode: 'once' | 'trust';
    messageId: string;
    fromAddr: string;
  } | null>(null);

  const orderedMessages = useMemo(
    () => [...messages].sort((a, b) => (b.sent_at || 0) - (a.sent_at || 0)),
    [messages]
  );
  const isSingle = orderedMessages.length === 1;
  const primary = orderedMessages[0];
  const hasAnyUnread = orderedMessages.some((m) => !m.is_read);
  const messageIdKey = orderedMessages.map((m) => m.id).join('|');

  useEffect(() => {
    if (orderedMessages.length === 0) {
      setExpandedIds(new Set());
    } else {
      setExpandedIds(new Set([orderedMessages[0].id]));
    }
    // Only reset expanded cards when switching to a different message/thread set
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [messageIdKey]);

  const toggleExpand = (msg: MessageDetail) => {
    const willExpand = !expandedIds.has(msg.id);
    setExpandedIds((prev) => {
      const next = new Set(prev);
      if (next.has(msg.id)) {
        next.delete(msg.id);
      } else {
        next.add(msg.id);
      }
      return next;
    });
    if (willExpand && !msg.is_read && onToggleRead) {
      onToggleRead([msg.id], true);
    }
  };

  const handleCopyOtp = async (code: string) => {
    await copyText(code);
    setCopiedOtp(code);
    onToast(`已复制验证码：${code}`);
    setTimeout(() => setCopiedOtp(null), 1800);
  };

  const handleTrustSender = async (messageId: string, fromAddr: string) => {
    try {
      await daemonCall('sender.trust', {
        match_type: 'email',
        match_value: fromAddr,
        trust: true,
      });
      setAllowOnceIds((prev) => new Set(prev).add(messageId));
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

  const [previewState, setPreviewState] = useState<{
    filename: string;
    mimeType: string;
    sizeBytes: number;
    localPath: string;
    loading: boolean;
    error: string | null;
    kind: 'image' | 'pdf' | 'text' | 'unsupported';
    objectUrl: string | null;
    textContent: string | null;
  } | null>(null);

  useEffect(() => {
    return () => {
      if (previewState?.objectUrl) {
        URL.revokeObjectURL(previewState.objectUrl);
      }
    };
  }, [previewState]);

  const closePreview = () => {
    setPreviewState((prev) => {
      if (prev?.objectUrl) {
        URL.revokeObjectURL(prev.objectUrl);
      }
      return null;
    });
  };

  const detectPreviewKind = (
    filename: string,
    mimeType: string
  ): 'image' | 'pdf' | 'text' | 'unsupported' => {
    const ext = filename.split('.').pop()?.toLowerCase() ?? '';
    const mime = mimeType.toLowerCase();
    if (
      mime.startsWith('image/') ||
      ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'svg', 'ico'].includes(ext)
    ) {
      return 'image';
    }
    if (mime === 'application/pdf' || ext === 'pdf') {
      return 'pdf';
    }
    if (
      mime.startsWith('text/') ||
      [
        'txt', 'md', 'json', 'csv', 'xml', 'log', 'yaml', 'yml', 'ini', 'toml',
        'html', 'htm', 'css', 'js', 'ts', 'tsx', 'jsx', 'py', 'rs', 'go', 'sql', 'sh', 'ps1',
      ].includes(ext)
    ) {
      return 'text';
    }
    return 'unsupported';
  };

  const base64ToBlob = (b64: string, mime: string): Blob => {
    const binary = atob(b64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    return new Blob([bytes], { type: mime });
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

  const handlePreviewAttachment = async (att: MessageDetail['attachments'][number]) => {
    const kind = detectPreviewKind(att.filename, att.mime_type);
    setPreviewState({
      filename: att.filename,
      mimeType: att.mime_type,
      sizeBytes: att.size_bytes,
      localPath: '',
      loading: true,
      error: null,
      kind,
      objectUrl: null,
      textContent: null,
    });
    try {
      const res = await daemonCall<{ local_path: string }>('sync.download_attachment', {
        attachment_id: att.id,
      });
      const localPath = res.local_path;
      if (kind === 'unsupported') {
        setPreviewState({
          filename: att.filename,
          mimeType: att.mime_type,
          sizeBytes: att.size_bytes,
          localPath,
          loading: false,
          error: null,
          kind,
          objectUrl: null,
          textContent: null,
        });
        return;
      }
      const data = await readPreviewFile(localPath);
      const effectiveMime =
        kind === 'pdf'
          ? 'application/pdf'
          : data.mime_type && data.mime_type !== 'application/octet-stream'
            ? data.mime_type
            : att.mime_type || 'application/octet-stream';

      if (kind === 'text') {
        const blob = base64ToBlob(data.base64, 'text/plain;charset=utf-8');
        const text = await blob.text();
        setPreviewState({
          filename: att.filename,
          mimeType: effectiveMime,
          sizeBytes: data.size_bytes,
          localPath,
          loading: false,
          error: null,
          kind,
          objectUrl: null,
          textContent: text,
        });
      } else {
        const blob = base64ToBlob(data.base64, effectiveMime);
        const objectUrl = URL.createObjectURL(blob);
        setPreviewState({
          filename: att.filename,
          mimeType: effectiveMime,
          sizeBytes: data.size_bytes,
          localPath,
          loading: false,
          error: null,
          kind,
          objectUrl,
          textContent: null,
        });
      }
    } catch (e) {
      setPreviewState((prev) =>
        prev
          ? {
              ...prev,
              loading: false,
              error: String(e),
            }
          : null
      );
    }
  };

  const handleExportEml = async (targetMessages: MessageDetail[]) => {
    if (targetMessages.length === 0) return;
    try {
      const targetDir = await pickFolder('选择导出 .eml 邮件的保存目录');
      if (!targetDir) return;
      const res = await daemonCall<{ exported_count: number; output_paths: string[] }>(
        'export.eml',
        {
          message_ids: targetMessages.map((m) => m.id),
          target_dir: targetDir,
          as_zip: false,
        }
      );
      const firstPath = res.output_paths[0];
      if (firstPath) {
        onToast(
          res.exported_count > 1
            ? `已导出 ${res.exported_count} 封邮件到：${targetDir}`
            : `已导出到：${firstPath}`
        );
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
          {onToggleRead && (
            <ActionBtn
              onClick={() =>
                onToggleRead(
                  messages.map((m) => m.id),
                  hasAnyUnread
                )
              }
              active={hasAnyUnread}
              title={
                isSingle
                  ? hasAnyUnread
                    ? '标为已读'
                    : '标为未读'
                  : hasAnyUnread
                    ? `全部标为已读 (${messages.length} 封)`
                    : `全部标为未读 (${messages.length} 封)`
              }
            >
              {hasAnyUnread ? (
                <MailOpen className="h-4 w-4" />
              ) : (
                <Mail className="h-4 w-4" />
              )}
            </ActionBtn>
          )}
          <ActionBtn
            onClick={() => handleToggleStar(primary)}
            active={primary.is_starred}
            title="星标 (S)"
          >
            <Star className={`h-4 w-4 ${primary.is_starred ? 'fill-amber-400 text-amber-400' : ''}`} />
          </ActionBtn>
          <ActionBtn
            onClick={async () => {
              const raw = primary.text_plain?.trim();
              const text =
                raw ||
                primary.html_sanitized
                  .replace(/<br\s*\/?>/gi, '\n')
                  .replace(/<\/p>/gi, '\n\n')
                  .replace(/<[^>]+>/g, '')
                  .trim();
              await copyText(text);
              onToast('已复制邮件正文');
            }}
            title="复制正文"
          >
            <Copy className="h-4 w-4" />
          </ActionBtn>
          <ActionBtn
            onClick={() => handleExportEml(isSingle ? [primary] : messages)}
            title={isSingle ? '导出 .eml' : `导出当前全部 ${messages.length} 封 (.eml)`}
          >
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
        {orderedMessages.map((msg) => {
          const allowOnce = allowOnceIds.has(msg.id);
          const expanded = isSingle || expandedIds.has(msg.id);
          return (
            <EmailCard
              key={msg.id}
              msg={msg}
              isDark={isDark}
              isSingle={isSingle}
              expanded={expanded}
              onToggleExpand={() => toggleExpand(msg)}
              onToggleRead={onToggleRead ? (isRead) => onToggleRead([msg.id], isRead) : undefined}
              onOpenContextMenu={onOpenContextMenu}
              onReply={(mode) => onReply(msg, mode)}
              onCopyBody={async () => {
                const raw = msg.text_plain?.trim();
                const text =
                  raw ||
                  msg.html_sanitized
                    .replace(/<br\s*\/?>/gi, '\n')
                    .replace(/<\/p>/gi, '\n\n')
                    .replace(/<[^>]+>/g, '')
                    .trim();
                await copyText(text);
                onToast('已复制邮件正文');
              }}
              allowOnce={allowOnce}
              onLoadImagesOnce={() =>
                setPendingImageAction({
                  mode: 'once',
                  messageId: msg.id,
                  fromAddr: msg.from_addr,
                })
              }
              onTrustSender={() =>
                setPendingImageAction({
                  mode: 'trust',
                  messageId: msg.id,
                  fromAddr: msg.from_addr,
                })
              }
              onPreviewAttachment={handlePreviewAttachment}
              onDownloadAttachment={handleDownloadAttachment}
              onExportOne={() => handleExportEml([msg])}
              onOpenLink={(url) => setPendingExternalUrl(url)}
            />
          );
        })}
      </div>

      {/* Attachment Preview Modal */}
      {previewState && (
        <div
          className="fixed inset-0 z-[80] flex items-center justify-center bg-slate-900/55 p-5 backdrop-blur-sm"
          onClick={closePreview}
        >
          <div
            className="flex h-[82vh] w-full max-w-4xl flex-col overflow-hidden rounded-2xl glass-modal"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between gap-3 border-b border-slate-200 px-5 py-3 dark:border-slate-800">
              <div className="flex min-w-0 items-center gap-2.5">
                <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-brand-600/10 text-brand-600 dark:bg-brand-500/20 dark:text-blue-300">
                  <FileText className="h-4 w-4" />
                </div>
                <div className="min-w-0">
                  <div className="truncate text-xs font-semibold text-slate-900 dark:text-slate-100">
                    {previewState.filename}
                  </div>
                  <div className="text-[11px] text-slate-400">
                    {formatBytes(previewState.sizeBytes)}
                  </div>
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-1.5">
                {previewState.localPath && (
                  <>
                    <button
                      type="button"
                      onClick={() => openLocalFile(previewState.localPath)}
                      className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                      外部打开
                    </button>
                    <button
                      type="button"
                      onClick={() => revealInExplorer(previewState.localPath)}
                      className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                    >
                      <Download className="h-3.5 w-3.5" />
                      定位文件
                    </button>
                  </>
                )}
                <button
                  type="button"
                  onClick={closePreview}
                  className="rounded-lg p-1.5 text-slate-400 hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800"
                >
                  <X className="h-4 w-4" />
                </button>
              </div>
            </div>

            <div className="flex min-h-0 flex-1 items-center justify-center overflow-auto bg-slate-100/60 p-4 dark:bg-slate-950/60">
              {previewState.loading ? (
                <div className="flex flex-col items-center gap-2 text-xs text-slate-500">
                  <RefreshCw className="h-5 w-5 animate-spin text-brand-600" />
                  <span>正在加载附件预览…</span>
                </div>
              ) : previewState.error ? (
                <div className="max-w-md space-y-3 text-center">
                  <div className="text-xs font-medium text-rose-600 dark:text-rose-400">
                    无法预览：{previewState.error}
                  </div>
                  {previewState.localPath && (
                    <button
                      type="button"
                      onClick={() => openLocalFile(previewState.localPath)}
                      className="inline-flex items-center gap-1.5 rounded-xl bg-brand-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-brand-700"
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                      使用系统默认程序打开
                    </button>
                  )}
                </div>
              ) : previewState.kind === 'image' && previewState.objectUrl ? (
                <img
                  src={previewState.objectUrl}
                  alt={previewState.filename}
                  className="max-h-full max-w-full rounded-lg object-contain shadow-sm"
                />
              ) : previewState.kind === 'pdf' && previewState.objectUrl ? (
                <iframe
                  src={previewState.objectUrl}
                  title={previewState.filename}
                  className="h-full w-full rounded-lg border border-slate-200 bg-white dark:border-slate-700"
                />
              ) : previewState.kind === 'text' && previewState.textContent !== null ? (
                <pre className="h-full w-full overflow-auto whitespace-pre-wrap break-words rounded-lg border border-slate-200 bg-white p-4 font-mono text-xs leading-relaxed text-slate-800 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100">
                  {previewState.textContent}
                </pre>
              ) : (
                <div className="flex max-w-sm flex-col items-center gap-3 text-center">
                  <div className="flex h-14 w-14 items-center justify-center rounded-2xl bg-white shadow-sm dark:bg-slate-800">
                    <Paperclip className="h-6 w-6 text-slate-400" />
                  </div>
                  <div>
                    <div className="text-sm font-medium text-slate-800 dark:text-slate-100">
                      暂不支持内嵌预览此格式
                    </div>
                    <div className="mt-1 text-xs text-slate-400">
                      {previewState.filename}（{formatBytes(previewState.sizeBytes)}）
                    </div>
                  </div>
                  {previewState.localPath && (
                    <button
                      type="button"
                      onClick={() => openLocalFile(previewState.localPath)}
                      className="inline-flex items-center gap-1.5 rounded-xl bg-brand-600 px-4 py-2 text-xs font-semibold text-white hover:bg-brand-700"
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                      使用系统默认程序打开
                    </button>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Remote image safety disclaimer confirmation dialog */}
      {pendingImageAction && (
        <div className="fixed inset-0 z-[75] flex items-center justify-center bg-slate-900/45 p-4 backdrop-blur-sm">
          <div className="w-full max-w-md overflow-hidden rounded-2xl glass-modal p-5">
            <div className="flex items-start gap-3">
              <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-amber-100 text-amber-600 dark:bg-amber-950/60 dark:text-amber-400">
                <ShieldAlert className="h-4.5 w-4.5" />
              </div>
              <div className="min-w-0 flex-1">
                <h3 className="text-sm font-semibold text-slate-900 dark:text-slate-100">
                  {pendingImageAction.mode === 'trust'
                    ? '确认始终信任此发件人并加载图片？'
                    : '确认加载远程图片？'}
                </h3>
                <p className="mt-1 text-xs leading-relaxed text-amber-700 dark:text-amber-300">
                  本软件不对外部图片安全负责，请保护隐私。加载远程图片可能会向发件人服务器发送您的 IP 地址和访问时间。
                </p>
                <div className="mt-2.5 truncate rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-1.5 font-mono text-[11px] text-slate-700 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200">
                  {pendingImageAction.fromAddr}
                </div>
              </div>
            </div>
            <div className="mt-4 flex items-center justify-end gap-2">
              <button
                onClick={() => setPendingImageAction(null)}
                className="rounded-lg px-3 py-1.5 text-xs text-slate-500 hover:bg-slate-100 dark:text-slate-400 dark:hover:bg-slate-800"
              >
                取消
              </button>
              <button
                onClick={async () => {
                  const action = pendingImageAction;
                  setPendingImageAction(null);
                  if (action.mode === 'once') {
                    setAllowOnceIds((prev) => new Set(prev).add(action.messageId));
                  } else {
                    await handleTrustSender(action.messageId, action.fromAddr);
                  }
                }}
                className="rounded-lg bg-brand-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-brand-700"
              >
                {pendingImageAction.mode === 'trust' ? '确认信任并加载' : '确认加载'}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* External link safety disclaimer confirmation dialog */}
      {pendingExternalUrl && (
        <div className="fixed inset-0 z-[75] flex items-center justify-center bg-slate-900/45 p-4 backdrop-blur-sm">
          <div className="w-full max-w-md overflow-hidden rounded-2xl glass-modal p-5">
            <div className="flex items-start gap-3">
              <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-amber-100 text-amber-600 dark:bg-amber-950/60 dark:text-amber-400">
                <ShieldAlert className="h-4.5 w-4.5" />
              </div>
              <div className="min-w-0 flex-1">
                <h3 className="text-sm font-semibold text-slate-900 dark:text-slate-100">
                  即将打开外部链接
                </h3>
                <p className="mt-1 text-xs leading-relaxed text-amber-700 dark:text-amber-300">
                  本软件不对链接安全负责，请保护隐私，确认网址可信后再继续访问。
                </p>
                <div className="mt-2.5 max-h-24 overflow-y-auto break-all rounded-lg border border-slate-200 bg-slate-50 px-2.5 py-2 font-mono text-[11px] text-slate-700 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-200">
                  {pendingExternalUrl}
                </div>
              </div>
            </div>
            <div className="mt-4 flex items-center justify-end gap-2">
              <button
                onClick={async () => {
                  await copyText(pendingExternalUrl);
                  onToast('已复制链接');
                }}
                className="rounded-lg border border-slate-200 px-3 py-1.5 text-xs font-medium text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:text-slate-300 dark:hover:bg-slate-800"
              >
                复制链接
              </button>
              <button
                onClick={() => setPendingExternalUrl(null)}
                className="rounded-lg px-3 py-1.5 text-xs text-slate-500 hover:bg-slate-100 dark:text-slate-400 dark:hover:bg-slate-800"
              >
                取消
              </button>
              <button
                onClick={async () => {
                  const target = pendingExternalUrl;
                  setPendingExternalUrl(null);
                  try {
                    await openExternalUrl(target);
                  } catch (e) {
                    onToast(`打开链接失败：${String(e)}`);
                  }
                }}
                className="inline-flex items-center gap-1.5 rounded-lg bg-brand-600 px-3.5 py-1.5 text-xs font-semibold text-white hover:bg-brand-700"
              >
                <ExternalLink className="h-3.5 w-3.5" />
                确认打开
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};

const EmailCard: React.FC<{
  msg: MessageDetail;
  isDark: boolean;
  isSingle: boolean;
  expanded: boolean;
  onToggleExpand: () => void;
  onToggleRead?: (isRead: boolean) => void;
  onOpenContextMenu?: (x: number, y: number, items: ContextMenuItem[]) => void;
  onReply: (mode: 'reply' | 'replyAll' | 'forward') => void;
  onCopyBody: () => void;
  allowOnce: boolean;
  onLoadImagesOnce: () => void;
  onTrustSender: () => void;
  onPreviewAttachment: (att: MessageDetail['attachments'][number]) => void;
  onDownloadAttachment: (id: string) => void;
  onExportOne: () => void;
  onOpenLink: (url: string) => void;
}> = ({
  msg,
  isDark,
  isSingle,
  expanded,
  onToggleExpand,
  onToggleRead,
  onOpenContextMenu,
  onReply,
  onCopyBody,
  allowOnce,
  onLoadImagesOnce,
  onTrustSender,
  onPreviewAttachment,
  onDownloadAttachment,
  onExportOne,
  onOpenLink,
}) => {
  const [showLinks, setShowLinks] = useState(false);
  const hasBlockedImages = msg.html_sanitized.includes('data-blocked-src=');
  const hasBlockedTrackers = msg.html_sanitized.includes('data-blocked-tracker=');
  const allowRemoteImages = allowOnce || msg.sender_trusted;

  const linkifiedHtml = useMemo(() => {
    const baseHtml = msg.html_sanitized
      ? msg.html_sanitized
      : `<pre>${escapeHtml(msg.text_plain)}</pre>`;
    return linkifyEmailHtml(baseHtml);
  }, [msg.html_sanitized, msg.text_plain]);

  const extractedLinks = useMemo(() => extractHttpLinks(linkifiedHtml), [linkifiedHtml]);

  const bodyHtml = useMemo(() => {
    return allowRemoteImages
      ? linkifiedHtml.replace(/data-blocked-src=/g, 'src=')
      : linkifiedHtml;
  }, [linkifiedHtml, allowRemoteImages]);

  const dateText = new Date(msg.sent_at * 1000).toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });

  const nonInlineAttachments = msg.attachments.filter((a) => !a.is_inline);

  const handleCardContextMenu = (e: React.MouseEvent, selectedText?: string) => {
    if (!onOpenContextMenu) return;
    e.preventDefault();
    e.stopPropagation();
    const items: ContextMenuItem[] = [];
    if (selectedText) {
      items.push({
        label: '复制选中内容',
        icon: <Copy className="h-3.5 w-3.5" />,
        onClick: () => copyText(selectedText),
      });
    }
    items.push({
      label: '复制邮件正文',
      icon: <Copy className="h-3.5 w-3.5" />,
      onClick: onCopyBody,
    });
    items.push({
      label: '回复此邮件',
      icon: <Reply className="h-3.5 w-3.5" />,
      dividerBefore: true,
      onClick: () => onReply('reply'),
    });
    items.push({
      label: '转发此邮件',
      icon: <Forward className="h-3.5 w-3.5" />,
      onClick: () => onReply('forward'),
    });
    if (onToggleRead) {
      items.push({
        label: msg.is_read ? '标为未读' : '标为已读',
        icon: msg.is_read ? <Mail className="h-3.5 w-3.5" /> : <MailOpen className="h-3.5 w-3.5" />,
        dividerBefore: true,
        onClick: () => onToggleRead(!msg.is_read),
      });
    }
    items.push({
      label: '导出此封 (.eml)',
      icon: <Download className="h-3.5 w-3.5" />,
      onClick: onExportOne,
    });
    onOpenContextMenu(e.clientX, e.clientY, items);
  };

  return (
    <div
      className={`flex shrink-0 flex-col overflow-hidden rounded-2xl border shadow-sm transition ${
        !msg.is_read
          ? 'border-blue-200/90 border-l-[4px] border-l-blue-600 bg-blue-50/40 dark:border-blue-500/30 dark:border-l-blue-400 dark:bg-blue-500/[0.07]'
          : 'border-slate-200/70 bg-white dark:border-white/[0.07] dark:bg-[#1a1a1e]'
      } ${isSingle ? 'min-h-full' : ''}`}
    >
      {/* Sender Row */}
      <div
        onClick={!isSingle ? onToggleExpand : undefined}
        onContextMenu={(e) => handleCardContextMenu(e)}
        className={`flex items-center justify-between gap-3 px-4 py-3 ${
          expanded ? 'border-b border-slate-100 dark:border-slate-800/80' : ''
        } ${!isSingle ? 'cursor-pointer select-none transition hover:bg-blue-50/50 dark:hover:bg-white/[0.04]' : ''}`}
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
          <div className="relative shrink-0">
            <div className="flex h-8 w-8 items-center justify-center rounded-full bg-brand-100 text-xs font-semibold text-brand-700 dark:bg-brand-600/25 dark:text-blue-300">
              {(msg.from_name || msg.from_addr || '?')[0].toUpperCase()}
            </div>
            {!msg.is_read && (
              <span className="absolute -right-0.5 -top-0.5 h-2.5 w-2.5 rounded-full bg-blue-600 ring-2 ring-white dark:bg-blue-400 dark:ring-[#1a1a1e]" />
            )}
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              {!msg.is_read && (
                <span className="shrink-0 rounded-full bg-blue-600 px-1.5 py-[1px] text-[9px] font-bold leading-tight text-white dark:bg-blue-500">
                  未读
                </span>
              )}
              <span
                className={`truncate text-sm ${
                  !msg.is_read
                    ? 'font-bold text-slate-950 dark:text-white'
                    : 'font-semibold text-slate-900 dark:text-slate-100'
                }`}
              >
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
        <div className="flex shrink-0 items-center gap-1.5">
          <div
            className={`text-xs ${
              !msg.is_read
                ? 'font-semibold text-blue-600 dark:text-blue-300'
                : 'text-slate-400'
            }`}
          >
            {dateText}
          </div>
          {!isSingle && onToggleRead && (
            <button
              onClick={(e) => {
                e.stopPropagation();
                onToggleRead(!msg.is_read);
              }}
              title={msg.is_read ? '标为未读' : '标为已读'}
              className={`rounded-md p-1 transition ${
                !msg.is_read
                  ? 'text-blue-600 hover:bg-blue-100 dark:text-blue-300 dark:hover:bg-blue-500/20'
                  : 'text-slate-400 hover:bg-slate-100 hover:text-brand-600 dark:hover:bg-slate-800 dark:hover:text-blue-300'
              }`}
            >
              {msg.is_read ? (
                <Mail className="h-3.5 w-3.5" />
              ) : (
                <MailOpen className="h-3.5 w-3.5" />
              )}
            </button>
          )}
          {!isSingle && (
            <button
              onClick={(e) => {
                e.stopPropagation();
                onExportOne();
              }}
              title="导出这一封 (.eml)"
              className="rounded-md p-1 text-slate-400 transition hover:bg-slate-100 hover:text-brand-600 dark:hover:bg-slate-800 dark:hover:text-blue-300"
            >
              <Download className="h-3.5 w-3.5" />
            </button>
          )}
        </div>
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
                    ? '已拦截远程图片与潜在追踪像素；本软件不对外部图片安全负责，请保护隐私'
                    : hasBlockedTrackers
                      ? '已拦截追踪像素（出于隐私保护，加载图片不会放行追踪器）'
                      : '已拦截远程图片；本软件不对外部图片安全负责，请保护隐私'}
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

          {/* External link safety disclaimer banner & quick open list */}
          {extractedLinks.length > 0 && (
            <div className="border-b border-slate-100 bg-slate-50/80 px-4 py-2 text-[11px] dark:border-slate-800/80 dark:bg-white/[0.03]">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 text-slate-500 dark:text-slate-400">
                  <Link2 className="h-3.5 w-3.5 shrink-0 text-amber-500" />
                  <span>本软件不对链接安全负责，请保护隐私，谨慎访问邮件内外部链接。</span>
                </div>
                <button
                  onClick={() => setShowLinks((v) => !v)}
                  className="shrink-0 rounded-md border border-slate-200 bg-white px-2 py-0.5 text-[11px] font-medium text-brand-600 transition hover:bg-brand-50 dark:border-slate-700 dark:bg-slate-800 dark:text-blue-300 dark:hover:bg-slate-700"
                >
                  {showLinks ? '收起链接' : `打开链接 (${extractedLinks.length})`}
                </button>
              </div>
              {showLinks && (
                <div className="mt-2 max-h-36 space-y-1 overflow-y-auto pr-1">
                  {extractedLinks.map((url) => (
                    <button
                      key={url}
                      onClick={() => onOpenLink(url)}
                      title={url}
                      className="flex w-full items-center gap-1.5 rounded-md px-2 py-1 text-left font-mono text-[11px] text-brand-600 transition hover:bg-brand-50 dark:text-blue-300 dark:hover:bg-white/10"
                    >
                      <ExternalLink className="h-3 w-3 shrink-0" />
                      <span className="truncate">{url}</span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}

          {/* Style-isolated Email Body (Shadow DOM) */}
          <div
            className={`px-4 py-3 ${isDark ? 'bg-[#1a1a1e]' : 'bg-white'} ${
              isSingle ? 'flex-1' : ''
            }`}
          >
            <EmailBodyShadow
              html={bodyHtml}
              isDark={isDark}
              onOpenLink={onOpenLink}
            />
          </div>

          {/* On-demand Attachments Bar */}
          {nonInlineAttachments.length > 0 && (
            <div className="flex flex-wrap gap-2 border-t border-slate-100 bg-slate-50/60 px-4 py-3 dark:border-slate-800 dark:bg-slate-900">
              {nonInlineAttachments.map((att) => (
                <div
                  key={att.id}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 bg-white pl-3 pr-1.5 py-1 text-xs text-slate-700 transition hover:border-brand-400 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200"
                >
                  <button
                    type="button"
                    onClick={() => onPreviewAttachment(att)}
                    className="inline-flex items-center gap-1.5 py-0.5 text-left hover:text-brand-700 dark:hover:text-blue-300"
                    title="预览附件"
                  >
                    <Paperclip className="h-3.5 w-3.5 shrink-0 text-slate-400" />
                    <span className="max-w-[180px] truncate font-medium">{att.filename}</span>
                    <span className="text-slate-400">{formatBytes(att.size_bytes)}</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => onPreviewAttachment(att)}
                    title="预览附件"
                    className="rounded p-1 text-slate-400 transition hover:bg-brand-600/10 hover:text-brand-600 dark:hover:bg-brand-500/20 dark:hover:text-blue-300"
                  >
                    <Eye className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={() => onDownloadAttachment(att.id)}
                    title="下载并使用系统默认程序打开"
                    className="rounded p-1 text-slate-400 transition hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-white/10 dark:hover:text-slate-200"
                  >
                    <Download className="h-3.5 w-3.5" />
                  </button>
                </div>
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
};

/**
 * Detect common reply/quote separators (QQ Mail, 163/126, Foxmail, Gmail, Outlook)
 * and wrap the quoted original message in a distinct collapsible card so users can
 * tell the new reply from the quoted original at a glance.
 */
function formatReplyAndQuote(html: string): string {
  // Skip expensive parsing on huge newsletter/marketing HTML payloads
  if (html.length > 150_000) return html;

  const quoteCard = (quoteContent: string, headerHint = '引用原文') => {
    const cleaned = quoteContent.trim();
    if (!cleaned) return '';
    return `<details class="sym-quote-card" open><summary class="sym-quote-summary"><span class="sym-quote-badge">原文</span><span class="sym-quote-hint">${escapeHtml(headerHint)}</span><span class="sym-quote-toggle">点击展开 / 收起</span></summary><div class="sym-quote-body">${cleaned}</div></details>`;
  };

  // 1) Common Chinese / English horizontal reply separators (strictly linear-time, no nested quantifiers!)
  const sepPatterns: RegExp[] = [
    /[-—–]{2,}\s{0,6}(?:原始邮件|原邮件|Original Message|转发邮件|Forwarded Message)(?:\s*\([^<\n)]{1,120}\))?\s{0,6}[-—–]{2,}/i,
    /在\s?\d{4}[-/年]\d{1,2}[-/月]\d{1,2}日?[^<\n]{0,80}写道[:：]/i,
    /On\s+[A-Z][a-z]{2},?\s+[^<\n]{4,100}wrote:/i,
  ];

  for (const re of sepPatterns) {
    const match = re.exec(html);
    if (match && match.index > 0) {
      const replyPart = html
        .slice(0, match.index)
        .replace(/(?:\s*<br\s*\/?>\s*)+$/i, '')
        .trim();
      const isDashSep = /^[-—–]{2,}/.test(match[0]);
      const rawQuote = (isDashSep ? html.slice(match.index + match[0].length) : html.slice(match.index))
        .replace(/^(?:\s*<br\s*\/?>\s*)+/i, '')
        .trim();
      // Only split when there is actual visible text in the reply part
      const replyText = replyPart.replace(/<[^>]+>/g, '').replace(/&nbsp;/g, ' ').trim();
      if (replyText.length > 0 && rawQuote.length > 0) {
        const senderInParens = /\(([^<\n)]{1,120})\)/.exec(match[0])?.[1]?.trim();
        const isForward = /Forwarded|转发邮件/i.test(match[0]);
        const headerHint = senderInParens
          ? `${isForward ? '转发邮件' : '原邮件'} · ${senderInParens}`
          : isForward
            ? '转发的原始邮件'
            : '引用原文';
        // Avoid leaving an unclosed <pre> tag across split boundary
        const fixReply =
          /<pre\b/i.test(replyPart) && !/<\/pre>/i.test(replyPart)
            ? `${replyPart}</pre>`
            : replyPart;
        const fixQuote =
          /<pre\b/i.test(replyPart) && !/<pre\b/i.test(rawQuote) && /<\/pre>/i.test(rawQuote)
            ? `<pre>${rawQuote}`
            : rawQuote;
        const replyBlock = `<div class="sym-reply-wrap"><div class="sym-reply-label">最新回复</div><div class="sym-reply-content">${fixReply}</div></div>`;
        return replyBlock + quoteCard(fixQuote, headerHint);
      }
    }
  }

  // 2) Gmail quote container (<div class="gmail_quote">)
  const gmailMatch = /<div\b[^>]*class\s*=\s*["'][^"']*gmail_quote[^"']*["'][^>]*>/i.exec(html);
  if (gmailMatch && gmailMatch.index > 0) {
    const replyPart = html.slice(0, gmailMatch.index).trim();
    const rawQuote = html.slice(gmailMatch.index).trim();
    const replyText = replyPart.replace(/<[^>]+>/g, '').replace(/&nbsp;/g, ' ').trim();
    if (replyText.length > 0 && rawQuote.length > 0) {
      return `<div class="sym-reply-wrap"><div class="sym-reply-label">最新回复</div><div class="sym-reply-content">${replyPart}</div></div>${quoteCard(rawQuote, '引用原文')}`;
    }
  }

  // 3) Top-level <blockquote> reply separator
  const bqMatch = /<blockquote\b[^>]*>/i.exec(html);
  if (bqMatch && bqMatch.index > 0) {
    const replyPart = html.slice(0, bqMatch.index).trim();
    const rawQuote = html.slice(bqMatch.index).trim();
    const replyText = replyPart.replace(/<[^>]+>/g, '').replace(/&nbsp;/g, ' ').trim();
    if (replyText.length > 0 && rawQuote.length > 0) {
      return `<div class="sym-reply-wrap"><div class="sym-reply-label">最新回复</div><div class="sym-reply-content">${replyPart}</div></div>${quoteCard(rawQuote, '引用原文')}`;
    }
  }

  return html;
}

const EmailBodyShadow: React.FC<{
  html: string;
  isDark: boolean;
  onOpenLink: (url: string) => void;
}> = ({ html, isDark, onOpenLink }) => {
  const hostRef = useRef<HTMLDivElement>(null);
  const shadowRef = useRef<ShadowRoot | null>(null);
  const onOpenLinkRef = useRef(onOpenLink);
  onOpenLinkRef.current = onOpenLink;

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const shadow = shadowRef.current ?? host.attachShadow({ mode: 'open' });
    shadowRef.current = shadow;

    const bg = isDark ? '#1a1a1e' : '#ffffff';
    const fg = isDark ? '#e5e7eb' : '#1e293b';
    const heading = isDark ? '#f8fafc' : '#0f172a';
    const link = isDark ? '#60a5fa' : '#2563eb';
    const codeBg = isDark ? 'rgba(255,255,255,0.08)' : '#f1f5f9';
    const borderSoft = isDark ? 'rgba(255,255,255,0.09)' : '#e2e8f0';
    const replyLabelBg = isDark ? 'rgba(59,130,246,0.18)' : '#eff6ff';
    const replyLabelFg = isDark ? '#93c5fd' : '#1d4ed8';
    const quoteBg = isDark ? 'rgba(255,255,255,0.035)' : '#f8fafc';
    const quoteHeaderBg = isDark ? 'rgba(255,255,255,0.055)' : '#f1f5f9';
    const quoteBorder = isDark ? 'rgba(148,163,184,0.35)' : '#cbd5e1';
    const quoteAccent = isDark ? '#64748b' : '#94a3b8';
    const quoteFg = isDark ? '#a1a1aa' : '#64748b';
    const badgeBg = isDark ? 'rgba(148,163,184,0.2)' : '#e2e8f0';
    const badgeFg = isDark ? '#cbd5e1' : '#475569';

    const formattedHtml = formatReplyAndQuote(html);

    shadow.innerHTML = `<style>
      :host { display: block; width: 100%; }
      .sym-body {
        margin: 0;
        padding: 8px 4px 12px;
        background: ${bg};
        color: ${fg};
        font-family: 'Segoe UI Variable Text', 'Microsoft YaHei UI', system-ui, -apple-system, sans-serif;
        font-size: 14px;
        line-height: 1.78;
        letter-spacing: 0.01em;
        word-break: break-word;
        overflow-x: auto;
        user-select: text !important;
        -webkit-user-select: text !important;
      }
      .sym-body * {
        user-select: text !important;
        -webkit-user-select: text !important;
      }
      .sym-body p { margin: 0.55em 0; }
      .sym-body h1, .sym-body h2, .sym-body h3, .sym-body h4 {
        color: ${heading};
        font-weight: 650;
        line-height: 1.4;
        margin: 0.9em 0 0.45em;
      }
      .sym-body img {
        max-width: 100%;
        height: auto;
        border-radius: 10px;
      }
      .sym-body img[data-blocked-tracker] { display: none !important; }
      .sym-body a {
        color: ${link};
        text-decoration: underline;
        text-underline-offset: 2px;
        cursor: pointer;
      }
      .sym-body a:hover { opacity: 0.82; }
      .sym-body hr {
        border: 0;
        border-top: 1px solid ${borderSoft};
        margin: 14px 0;
      }
      .sym-body code {
        background: ${codeBg};
        padding: 2px 6px;
        border-radius: 6px;
        font-family: ui-monospace, 'Cascadia Code', Consolas, monospace;
        font-size: 12.5px;
      }
      .sym-body pre {
        white-space: pre-wrap;
        font-family: inherit;
        background: transparent;
        margin: 0.4em 0;
        padding: 0;
        line-height: 1.78;
      }
      .sym-body table {
        max-width: 100%;
        border-collapse: collapse;
      }
      .sym-body blockquote {
        margin: 10px 0;
        padding: 10px 14px;
        border-left: 3px solid ${quoteAccent};
        border-radius: 0 10px 10px 0;
        background: ${quoteBg};
        color: ${quoteFg};
        font-size: 13px;
        line-height: 1.65;
      }
      /* Reply vs Quoted Original clear visual separation */
      .sym-reply-wrap {
        margin-bottom: 14px;
      }
      .sym-reply-label {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        margin-bottom: 8px;
        padding: 2px 8px;
        border-radius: 9999px;
        background: ${replyLabelBg};
        color: ${replyLabelFg};
        font-size: 11px;
        font-weight: 600;
        letter-spacing: 0.02em;
      }
      .sym-reply-content {
        color: ${heading};
        font-size: 14.5px;
        line-height: 1.82;
      }
      .sym-quote-card {
        margin-top: 14px;
        border: 1px solid ${borderSoft};
        border-left: 3px solid ${quoteBorder};
        border-radius: 12px;
        background: ${quoteBg};
        overflow: hidden;
      }
      .sym-quote-summary {
        display: flex;
        align-items: center;
        gap: 8px;
        padding: 8px 12px;
        background: ${quoteHeaderBg};
        color: ${quoteFg};
        font-size: 12px;
        cursor: pointer;
        user-select: none;
        list-style: none;
      }
      .sym-quote-summary::-webkit-details-marker { display: none; }
      .sym-quote-summary:hover { filter: brightness(0.97); }
      .sym-quote-badge {
        display: inline-block;
        padding: 1px 6px;
        border-radius: 6px;
        background: ${badgeBg};
        color: ${badgeFg};
        font-size: 10.5px;
        font-weight: 600;
      }
      .sym-quote-hint {
        font-weight: 500;
      }
      .sym-quote-toggle {
        margin-left: auto;
        font-size: 11px;
        opacity: 0.72;
      }
      .sym-quote-body {
        padding: 10px 14px 12px;
        color: ${quoteFg};
        font-size: 13px;
        line-height: 1.68;
        border-top: 1px solid ${borderSoft};
      }
      .sym-quote-body blockquote {
        margin: 8px 0 0;
        border-left-color: ${quoteBorder};
      }
    </style><div class="sym-body">${formattedHtml}</div>`;

    // Defensive cleanup: remove any unexpected script tags if present
    shadow.querySelectorAll('script').forEach((el) => el.remove());

    // In dark mode, brighten unreadable dark inline text colors without layout thrashing
    if (isDark) {
      const parseRgb = (css: string): [number, number, number, number] | null => {
        const m = css.match(/rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)(?:\s*,\s*([\d.]+))?\s*\)/i);
        if (!m) return null;
        return [Number(m[1]), Number(m[2]), Number(m[3]), m[4] === undefined ? 1 : Number(m[4])];
      };
      const luminance = ([r, g, b]: [number, number, number, number]) => 0.299 * r + 0.587 * g + 0.114 * b;
      const bgCache = new WeakMap<HTMLElement, boolean>();
      const effectiveBgIsLight = (node: HTMLElement): boolean => {
        if (bgCache.has(node)) return bgCache.get(node)!;
        const parsed = parseRgb(window.getComputedStyle(node).backgroundColor);
        let result = false;
        if (parsed && parsed[3] > 0.2) {
          result = luminance(parsed) > 150;
        } else if (node.parentElement) {
          result = effectiveBgIsLight(node.parentElement);
        }
        bgCache.set(node, result);
        return result;
      };

      const container = shadow.querySelector('.sym-body');
      if (container) {
        // Phase 1: READ only (only elements with inline style or color attribute, capped at 400)
        const candidates = container.querySelectorAll('[style],[color]');
        const updates: Array<[HTMLElement, string]> = [];
        const limit = Math.min(candidates.length, 400);
        for (let i = 0; i < limit; i++) {
          const el = candidates[i] as HTMLElement;
          const computed = window.getComputedStyle(el);
          const fg = parseRgb(computed.color);
          if (!fg) continue;
          if (luminance(fg) < 125 && !effectiveBgIsLight(el)) {
            updates.push([el, el.tagName === 'A' ? '#60a5fa' : '#e5e7eb']);
          }
        }
        // Phase 2: WRITE only (single reflow)
        for (const [el, color] of updates) {
          el.style.setProperty('color', color, 'important');
        }
      }
    }

    const handleClick = (e: Event) => {
      const target = e.target as HTMLElement | null;
      const anchor = target?.closest?.('a[href]') as HTMLAnchorElement | null;
      if (!anchor) return;
      const href = anchor.getAttribute('href')?.trim();
      if (!href) return;
      e.preventDefault();
      e.stopPropagation();
      if (/^(https?:|mailto:)/i.test(href)) {
        onOpenLinkRef.current(href);
      }
    };

    const handleCopy = (e: ClipboardEvent) => {
      const getSel = (shadow as ShadowRoot & { getSelection?: () => Selection | null }).getSelection;
      const sel = getSel ? getSel.call(shadow) : window.getSelection();
      const text = sel?.toString() ?? '';
      if (text && e.clipboardData) {
        e.clipboardData.setData('text/plain', text);
        e.preventDefault();
      }
    };

    shadow.addEventListener('click', handleClick);
    shadow.addEventListener('copy', handleCopy as EventListener);
    return () => {
      shadow.removeEventListener('click', handleClick);
      shadow.removeEventListener('copy', handleCopy as EventListener);
    };
  }, [html, isDark]);

  return <div ref={hostRef} className="w-full" />;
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
