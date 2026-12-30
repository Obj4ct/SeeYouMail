import React, { useMemo, useState } from 'react';
import {
  Code2,
  Copy,
  Download,
  ExternalLink,
  Eye,
  FileText,
  Image as ImageIcon,
  Music,
  Paperclip,
  RefreshCw,
  RotateCw,
  Table2,
  Video,
  X,
  ZoomIn,
  ZoomOut,
} from 'lucide-react';
import { formatBytes, openExternalUrl, openLocalFile, revealInExplorer } from '../api';

export type PreviewKind =
  | 'image'
  | 'pdf'
  | 'markdown'
  | 'html'
  | 'csv'
  | 'json'
  | 'text'
  | 'audio'
  | 'video'
  | 'unsupported';

export interface PreviewState {
  filename: string;
  mimeType: string;
  sizeBytes: number;
  localPath: string;
  loading: boolean;
  error: string | null;
  kind: PreviewKind;
  objectUrl: string | null;
  textContent: string | null;
}

const IMAGE_MIME_BY_EXT: Record<string, string> = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  webp: 'image/webp',
  bmp: 'image/bmp',
  svg: 'image/svg+xml',
  ico: 'image/x-icon',
  avif: 'image/avif',
  tif: 'image/tiff',
  tiff: 'image/tiff',
};

const AUDIO_MIME_BY_EXT: Record<string, string> = {
  mp3: 'audio/mpeg',
  wav: 'audio/wav',
  ogg: 'audio/ogg',
  opus: 'audio/ogg',
  m4a: 'audio/mp4',
  aac: 'audio/aac',
  flac: 'audio/flac',
};

const VIDEO_MIME_BY_EXT: Record<string, string> = {
  mp4: 'video/mp4',
  m4v: 'video/mp4',
  webm: 'video/webm',
  mov: 'video/quicktime',
  ogv: 'video/ogg',
};

const TEXT_EXTENSIONS = new Set([
  'txt', 'log', 'xml', 'yaml', 'yml', 'ini', 'toml', 'conf', 'cfg', 'env', 'properties',
  'css', 'scss', 'less', 'js', 'mjs', 'cjs', 'ts', 'tsx', 'jsx', 'vue', 'svelte',
  'py', 'rs', 'go', 'java', 'kt', 'swift', 'c', 'h', 'cpp', 'hpp', 'cs', 'php', 'rb',
  'sql', 'sh', 'bash', 'zsh', 'ps1', 'bat', 'cmd', 'diff', 'patch', 'gitignore',
  'dockerfile', 'makefile', 'license', 'readme',
]);

export function getFileExtension(filename: string): string {
  const base = filename.split(/[/\\]/).pop() ?? filename;
  const idx = base.lastIndexOf('.');
  if (idx <= 0) return base.toLowerCase();
  return base.slice(idx + 1).toLowerCase();
}

export function detectPreviewKind(filename: string, mimeType: string): PreviewKind {
  const ext = getFileExtension(filename);
  const mime = mimeType.toLowerCase();

  if (mime === 'application/pdf' || ext === 'pdf') return 'pdf';
  if (ext in IMAGE_MIME_BY_EXT || mime.startsWith('image/')) return 'image';
  if (ext === 'md' || ext === 'markdown' || mime.includes('markdown')) return 'markdown';
  if (ext === 'html' || ext === 'htm' || mime === 'text/html') return 'html';
  if (ext === 'csv' || ext === 'tsv' || mime === 'text/csv' || mime === 'text/tab-separated-values') {
    return 'csv';
  }
  if (ext === 'json' || mime === 'application/json') return 'json';
  if (ext in VIDEO_MIME_BY_EXT || mime.startsWith('video/')) return 'video';
  if (ext in AUDIO_MIME_BY_EXT || mime.startsWith('audio/')) return 'audio';
  if (mime.startsWith('text/') || TEXT_EXTENSIONS.has(ext)) return 'text';
  return 'unsupported';
}

export function resolveEffectiveMime(
  filename: string,
  kind: PreviewKind,
  backendMime: string,
  attachmentMime: string
): string {
  const ext = getFileExtension(filename);
  if (kind === 'pdf') return 'application/pdf';
  if (kind === 'image' && IMAGE_MIME_BY_EXT[ext]) return IMAGE_MIME_BY_EXT[ext];
  if (kind === 'audio' && AUDIO_MIME_BY_EXT[ext]) return AUDIO_MIME_BY_EXT[ext];
  if (kind === 'video' && VIDEO_MIME_BY_EXT[ext]) return VIDEO_MIME_BY_EXT[ext];
  if (backendMime && backendMime !== 'application/octet-stream') return backendMime;
  if (attachmentMime && attachmentMime !== 'application/octet-stream') return attachmentMime;
  return 'application/octet-stream';
}

function sanitizeUrl(url: string): string {
  const trimmed = url.trim();
  if (/^(https?:|mailto:|#)/i.test(trimmed)) return trimmed;
  return '#';
}

function parseDelimitedRows(text: string, delimiter: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let cell = '';
  let inQuotes = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    const next = text[i + 1];
    if (inQuotes) {
      if (ch === '"' && next === '"') {
        cell += '"';
        i++;
      } else if (ch === '"') {
        inQuotes = false;
      } else {
        cell += ch;
      }
    } else if (ch === '"') {
      inQuotes = true;
    } else if (ch === delimiter) {
      row.push(cell);
      cell = '';
    } else if (ch === '\r' && next === '\n') {
      row.push(cell);
      rows.push(row);
      row = [];
      cell = '';
      i++;
    } else if (ch === '\n' || ch === '\r') {
      row.push(cell);
      rows.push(row);
      row = [];
      cell = '';
    } else {
      cell += ch;
    }
  }
  if (cell.length > 0 || row.length > 0) {
    row.push(cell);
    rows.push(row);
  }
  return rows.filter((r) => r.some((c) => c.trim().length > 0));
}

function renderInlineMarkdown(text: string): React.ReactNode[] {
  const nodes: React.ReactNode[] = [];
  const pattern =
    /(`[^`]+`|\*\*[^*]+\*\*|__[^_]+__|~~[^~]+~~|\*[^*]+\*|_[^_]+_|\[[^\]]+\]\([^)]+\))/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  let key = 0;

  while ((match = pattern.exec(text)) !== null) {
    if (match.index > lastIndex) {
      nodes.push(text.slice(lastIndex, match.index));
    }
    const token = match[0];
    if (token.startsWith('`')) {
      nodes.push(
        <code
          key={key++}
          className="rounded bg-slate-100 px-1.5 py-0.5 font-mono text-[0.9em] text-rose-600 dark:bg-slate-800 dark:text-rose-300"
        >
          {token.slice(1, -1)}
        </code>
      );
    } else if (token.startsWith('**') || token.startsWith('__')) {
      nodes.push(
        <strong key={key++} className="font-semibold text-slate-900 dark:text-white">
          {token.slice(2, -2)}
        </strong>
      );
    } else if (token.startsWith('~~')) {
      nodes.push(
        <del key={key++} className="opacity-70">
          {token.slice(2, -2)}
        </del>
      );
    } else if (token.startsWith('*') || token.startsWith('_')) {
      nodes.push(
        <em key={key++} className="italic">
          {token.slice(1, -1)}
        </em>
      );
    } else if (token.startsWith('[')) {
      const m = token.match(/^\[([^\]]+)\]\(([^)]+)\)$/);
      if (m) {
        const href = sanitizeUrl(m[2]);
        nodes.push(
          <a
            key={key++}
            href={href}
            onClick={(e) => {
              e.preventDefault();
              if (href !== '#' && !href.startsWith('#')) {
                openExternalUrl(href).catch(() => {});
              }
            }}
            className="text-brand-600 underline decoration-brand-600/40 underline-offset-2 hover:text-brand-700 dark:text-blue-400"
          >
            {m[1]}
          </a>
        );
      } else {
        nodes.push(token);
      }
    }
    lastIndex = match.index + token.length;
  }
  if (lastIndex < text.length) {
    nodes.push(text.slice(lastIndex));
  }
  return nodes;
}

const MarkdownPreview: React.FC<{ content: string }> = ({ content }) => {
  const blocks = useMemo(() => {
    const lines = content.replace(/\r\n/g, '\n').split('\n');
    const out: React.ReactNode[] = [];
    let i = 0;
    let key = 0;

    while (i < lines.length) {
      const line = lines[i];

      // Fenced code block
      if (/^```/.test(line.trim())) {
        const lang = line.trim().slice(3).trim();
        const codeLines: string[] = [];
        i++;
        while (i < lines.length && !/^```/.test(lines[i].trim())) {
          codeLines.push(lines[i]);
          i++;
        }
        i++;
        out.push(
          <div
            key={key++}
            className="my-3 overflow-hidden rounded-lg border border-slate-200 bg-slate-900 dark:border-slate-700"
          >
            {lang && (
              <div className="border-b border-slate-700/80 px-3 py-1 font-mono text-[10px] uppercase tracking-wider text-slate-400">
                {lang}
              </div>
            )}
            <pre className="overflow-x-auto p-3 font-mono text-xs leading-relaxed text-slate-100">
              <code>{codeLines.join('\n')}</code>
            </pre>
          </div>
        );
        continue;
      }

      // Horizontal rule
      if (/^(-{3,}|\*{3,}|_{3,})$/.test(line.trim())) {
        out.push(<hr key={key++} className="my-4 border-slate-200 dark:border-slate-700" />);
        i++;
        continue;
      }

      // Heading
      const heading = line.match(/^(#{1,6})\s+(.*)$/);
      if (heading) {
        const level = heading[1].length;
        const text = heading[2];
        const cls =
          level === 1
            ? 'mt-5 mb-2.5 border-b border-slate-200 pb-1.5 text-xl font-bold text-slate-900 dark:border-slate-700 dark:text-white'
            : level === 2
              ? 'mt-4 mb-2 text-lg font-bold text-slate-900 dark:text-white'
              : level === 3
                ? 'mt-3.5 mb-1.5 text-base font-semibold text-slate-900 dark:text-slate-100'
                : 'mt-3 mb-1 text-sm font-semibold text-slate-800 dark:text-slate-200';
        out.push(
          <div key={key++} className={cls}>
            {renderInlineMarkdown(text)}
          </div>
        );
        i++;
        continue;
      }

      // Markdown table
      if (
        line.includes('|') &&
        i + 1 < lines.length &&
        /^\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)+\|?$/.test(lines[i + 1].trim())
      ) {
        const splitRow = (r: string) =>
          r
            .trim()
            .replace(/^\|/, '')
            .replace(/\|$/, '')
            .split('|')
            .map((c) => c.trim());
        const headers = splitRow(line);
        i += 2;
        const bodyRows: string[][] = [];
        while (i < lines.length && lines[i].includes('|') && lines[i].trim() !== '') {
          bodyRows.push(splitRow(lines[i]));
          i++;
        }
        out.push(
          <div key={key++} className="my-3 overflow-x-auto rounded-lg border border-slate-200 dark:border-slate-700">
            <table className="min-w-full border-collapse text-xs">
              <thead className="bg-slate-50 dark:bg-slate-800">
                <tr>
                  {headers.map((h, idx) => (
                    <th
                      key={idx}
                      className="border-b border-slate-200 px-3 py-2 text-left font-semibold text-slate-800 dark:border-slate-700 dark:text-slate-100"
                    >
                      {renderInlineMarkdown(h)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {bodyRows.map((r, rIdx) => (
                  <tr key={rIdx} className="odd:bg-white even:bg-slate-50/50 dark:odd:bg-slate-900 dark:even:bg-slate-800/30">
                    {headers.map((_, cIdx) => (
                      <td
                        key={cIdx}
                        className="border-b border-slate-100 px-3 py-1.5 text-slate-700 dark:border-slate-800 dark:text-slate-300"
                      >
                        {renderInlineMarkdown(r[cIdx] ?? '')}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
        continue;
      }

      // Blockquote
      if (/^>\s?/.test(line)) {
        const quoteLines: string[] = [];
        while (i < lines.length && /^>\s?/.test(lines[i])) {
          quoteLines.push(lines[i].replace(/^>\s?/, ''));
          i++;
        }
        out.push(
          <blockquote
            key={key++}
            className="my-2.5 border-l-3 border-brand-500/70 bg-slate-50 px-3.5 py-2 text-xs text-slate-600 dark:bg-slate-800/50 dark:text-slate-300"
          >
            {quoteLines.map((ql, idx) => (
              <div key={idx}>{renderInlineMarkdown(ql)}</div>
            ))}
          </blockquote>
        );
        continue;
      }

      // Unordered list
      if (/^\s*[-*+]\s+/.test(line)) {
        const items: string[] = [];
        while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
          items.push(lines[i].replace(/^\s*[-*+]\s+/, ''));
          i++;
        }
        out.push(
          <ul key={key++} className="my-2 list-disc space-y-1 pl-5 text-xs text-slate-700 dark:text-slate-200">
            {items.map((item, idx) => {
              const todo = item.match(/^\[([ xX])\]\s+(.*)$/);
              if (todo) {
                return (
                  <li key={idx} className="list-none -ml-4 flex items-start gap-2">
                    <input type="checkbox" checked={todo[1].toLowerCase() === 'x'} readOnly className="mt-0.5 accent-brand-600" />
                    <span>{renderInlineMarkdown(todo[2])}</span>
                  </li>
                );
              }
              return <li key={idx}>{renderInlineMarkdown(item)}</li>;
            })}
          </ul>
        );
        continue;
      }

      // Ordered list
      if (/^\s*\d+\.\s+/.test(line)) {
        const items: string[] = [];
        while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
          items.push(lines[i].replace(/^\s*\d+\.\s+/, ''));
          i++;
        }
        out.push(
          <ol key={key++} className="my-2 list-decimal space-y-1 pl-5 text-xs text-slate-700 dark:text-slate-200">
            {items.map((item, idx) => (
              <li key={idx}>{renderInlineMarkdown(item)}</li>
            ))}
          </ol>
        );
        continue;
      }

      // Blank line
      if (line.trim() === '') {
        i++;
        continue;
      }

      // Paragraph
      const paraLines: string[] = [];
      while (
        i < lines.length &&
        lines[i].trim() !== '' &&
        !/^(#{1,6}\s|```|>\s?|\s*[-*+]\s+|\s*\d+\.\s+|(-{3,}|\*{3,}|_{3,})$)/.test(lines[i])
      ) {
        paraLines.push(lines[i]);
        i++;
      }
      out.push(
        <p key={key++} className="my-2 text-xs leading-relaxed text-slate-700 dark:text-slate-200">
          {renderInlineMarkdown(paraLines.join(' '))}
        </p>
      );
    }

    return out;
  }, [content]);

  return (
    <div className="h-full w-full overflow-auto rounded-lg border border-slate-200 bg-white px-7 py-5 dark:border-slate-700 dark:bg-slate-900">
      <div className="mx-auto max-w-3xl">{blocks}</div>
    </div>
  );
};

interface Props {
  state: PreviewState;
  onClose: () => void;
  onToast: (text: string) => void;
}

export const AttachmentPreviewModal: React.FC<Props> = ({ state, onClose, onToast }) => {
  const [viewMode, setViewMode] = useState<'rendered' | 'raw'>('rendered');
  const [zoom, setZoom] = useState(1);
  const [rotation, setRotation] = useState(0);

  const supportsToggle =
    state.kind === 'markdown' ||
    state.kind === 'html' ||
    state.kind === 'csv' ||
    state.kind === 'json';

  const formattedJson = useMemo(() => {
    if (state.kind !== 'json' || state.textContent === null) return null;
    try {
      return JSON.stringify(JSON.parse(state.textContent), null, 2);
    } catch {
      return state.textContent;
    }
  }, [state.kind, state.textContent]);

  const csvRows = useMemo(() => {
    if (state.kind !== 'csv' || state.textContent === null) return [];
    const ext = getFileExtension(state.filename);
    const delimiter = ext === 'tsv' ? '\t' : ',';
    return parseDelimitedRows(state.textContent, delimiter).slice(0, 500);
  }, [state.kind, state.textContent, state.filename]);

  const handleCopyText = async () => {
    if (!state.textContent) return;
    try {
      await navigator.clipboard.writeText(state.textContent);
      onToast('已复制文件内容');
    } catch {
      onToast('复制失败');
    }
  };

  const HeaderIcon = () => {
    if (state.kind === 'image') return <ImageIcon className="h-4 w-4" />;
    if (state.kind === 'video') return <Video className="h-4 w-4" />;
    if (state.kind === 'audio') return <Music className="h-4 w-4" />;
    if (state.kind === 'csv') return <Table2 className="h-4 w-4" />;
    if (state.kind === 'json') return <Code2 className="h-4 w-4" />;
    return <FileText className="h-4 w-4" />;
  };

  const kindLabel: Record<PreviewKind, string> = {
    image: '图片',
    pdf: 'PDF 文档',
    markdown: 'Markdown',
    html: 'HTML 网页',
    csv: '表格',
    json: 'JSON',
    text: '文本',
    audio: '音频',
    video: '视频',
    unsupported: '附件',
  };

  return (
    <div
      className="fixed inset-0 z-[80] flex items-center justify-center bg-slate-900/55 p-5 backdrop-blur-sm"
      onClick={onClose}
    >
      <div
        className="flex h-[84vh] w-full max-w-5xl flex-col overflow-hidden rounded-2xl glass-modal"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-3 border-b border-slate-200 px-5 py-3 dark:border-slate-800">
          <div className="flex min-w-0 items-center gap-2.5">
            <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-brand-600/10 text-brand-600 dark:bg-brand-500/20 dark:text-blue-300">
              <HeaderIcon />
            </div>
            <div className="min-w-0">
              <div className="truncate text-xs font-semibold text-slate-900 dark:text-slate-100">
                {state.filename}
              </div>
              <div className="text-[11px] text-slate-400">
                {kindLabel[state.kind]} · {formatBytes(state.sizeBytes)}
              </div>
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-1.5">
            {state.kind === 'image' && state.objectUrl && (
              <div className="mr-1 flex items-center gap-0.5 rounded-lg border border-slate-200 bg-white p-0.5 dark:border-slate-700 dark:bg-slate-800">
                <button
                  type="button"
                  title="缩小"
                  onClick={() => setZoom((z) => Math.max(0.25, +(z - 0.25).toFixed(2)))}
                  className="rounded p-1 text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-700"
                >
                  <ZoomOut className="h-3.5 w-3.5" />
                </button>
                <button
                  type="button"
                  title="重置缩放"
                  onClick={() => {
                    setZoom(1);
                    setRotation(0);
                  }}
                  className="min-w-[44px] rounded px-1 py-0.5 font-mono text-[11px] text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-slate-700"
                >
                  {Math.round(zoom * 100)}%
                </button>
                <button
                  type="button"
                  title="放大"
                  onClick={() => setZoom((z) => Math.min(4, +(z + 0.25).toFixed(2)))}
                  className="rounded p-1 text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-700"
                >
                  <ZoomIn className="h-3.5 w-3.5" />
                </button>
                <button
                  type="button"
                  title="旋转 90°"
                  onClick={() => setRotation((r) => (r + 90) % 360)}
                  className="rounded p-1 text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-700"
                >
                  <RotateCw className="h-3.5 w-3.5" />
                </button>
              </div>
            )}

            {supportsToggle && state.textContent !== null && (
              <div className="mr-1 flex items-center rounded-lg border border-slate-200 bg-white p-0.5 text-[11px] dark:border-slate-700 dark:bg-slate-800">
                <button
                  type="button"
                  onClick={() => setViewMode('rendered')}
                  className={`inline-flex items-center gap-1 rounded px-2 py-1 font-medium transition ${
                    viewMode === 'rendered'
                      ? 'bg-brand-600 text-white'
                      : 'text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-700'
                  }`}
                >
                  <Eye className="h-3 w-3" />
                  {state.kind === 'json' ? '格式化' : state.kind === 'csv' ? '表格' : '渲染'}
                </button>
                <button
                  type="button"
                  onClick={() => setViewMode('raw')}
                  className={`inline-flex items-center gap-1 rounded px-2 py-1 font-medium transition ${
                    viewMode === 'raw'
                      ? 'bg-brand-600 text-white'
                      : 'text-slate-600 hover:bg-slate-100 dark:text-slate-300 dark:hover:bg-slate-700'
                  }`}
                >
                  <Code2 className="h-3 w-3" />
                  源码
                </button>
              </div>
            )}

            {state.textContent !== null && (
              <button
                type="button"
                onClick={handleCopyText}
                className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
              >
                <Copy className="h-3.5 w-3.5" />
                复制
              </button>
            )}

            {state.localPath && (
              <>
                <button
                  type="button"
                  onClick={() => openLocalFile(state.localPath)}
                  className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  外部打开
                </button>
                <button
                  type="button"
                  onClick={() => revealInExplorer(state.localPath)}
                  className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-200 dark:hover:bg-slate-700"
                >
                  <Download className="h-3.5 w-3.5" />
                  定位文件
                </button>
              </>
            )}

            <button
              type="button"
              onClick={onClose}
              className="rounded-lg p-1.5 text-slate-400 hover:bg-slate-100 hover:text-slate-700 dark:hover:bg-slate-800"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        <div className="flex min-h-0 flex-1 items-center justify-center overflow-auto bg-slate-100/60 p-4 dark:bg-slate-950/60">
          {state.loading ? (
            <div className="flex flex-col items-center gap-2 text-xs text-slate-500">
              <RefreshCw className="h-5 w-5 animate-spin text-brand-600" />
              <span>正在加载附件预览…</span>
            </div>
          ) : state.error ? (
            <div className="max-w-md space-y-3 text-center">
              <div className="text-xs font-medium text-rose-600 dark:text-rose-400">
                无法预览：{state.error}
              </div>
              {state.localPath && (
                <button
                  type="button"
                  onClick={() => openLocalFile(state.localPath)}
                  className="inline-flex items-center gap-1.5 rounded-xl bg-brand-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-brand-700"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  使用系统默认程序打开
                </button>
              )}
            </div>
          ) : state.kind === 'image' && state.objectUrl ? (
            <div className="flex h-full w-full items-center justify-center overflow-auto">
              <img
                src={state.objectUrl}
                alt={state.filename}
                style={{
                  transform: `scale(${zoom}) rotate(${rotation}deg)`,
                  transition: 'transform 160ms ease',
                }}
                className="max-h-full max-w-full rounded-lg object-contain shadow-sm"
              />
            </div>
          ) : state.kind === 'pdf' && state.objectUrl ? (
            <iframe
              src={state.objectUrl}
              title={state.filename}
              className="h-full w-full rounded-lg border border-slate-200 bg-white dark:border-slate-700"
            />
          ) : state.kind === 'markdown' && state.textContent !== null ? (
            viewMode === 'rendered' ? (
              <MarkdownPreview content={state.textContent} />
            ) : (
              <pre className="h-full w-full overflow-auto whitespace-pre-wrap break-words rounded-lg border border-slate-200 bg-white p-4 font-mono text-xs leading-relaxed text-slate-800 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100">
                {state.textContent}
              </pre>
            )
          ) : state.kind === 'html' && state.textContent !== null ? (
            viewMode === 'rendered' ? (
              <iframe
                sandbox=""
                srcDoc={state.textContent}
                title={state.filename}
                className="h-full w-full rounded-lg border border-slate-200 bg-white dark:border-slate-700"
              />
            ) : (
              <pre className="h-full w-full overflow-auto whitespace-pre-wrap break-words rounded-lg border border-slate-200 bg-white p-4 font-mono text-xs leading-relaxed text-slate-800 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100">
                {state.textContent}
              </pre>
            )
          ) : state.kind === 'csv' && state.textContent !== null ? (
            viewMode === 'rendered' && csvRows.length > 0 ? (
              <div className="h-full w-full overflow-auto rounded-lg border border-slate-200 bg-white dark:border-slate-700 dark:bg-slate-900">
                <table className="min-w-full border-collapse text-xs">
                  <thead className="sticky top-0 bg-slate-100 dark:bg-slate-800">
                    <tr>
                      <th className="w-10 border-b border-r border-slate-200 px-2 py-2 text-center font-mono text-[10px] text-slate-400 dark:border-slate-700">
                        #
                      </th>
                      {csvRows[0].map((cell, idx) => (
                        <th
                          key={idx}
                          className="border-b border-r border-slate-200 px-3 py-2 text-left font-semibold text-slate-800 dark:border-slate-700 dark:text-slate-100"
                        >
                          {cell}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {csvRows.slice(1).map((row, rIdx) => (
                      <tr
                        key={rIdx}
                        className="odd:bg-white even:bg-slate-50/60 hover:bg-brand-50/40 dark:odd:bg-slate-900 dark:even:bg-slate-800/30 dark:hover:bg-brand-900/20"
                      >
                        <td className="border-b border-r border-slate-100 px-2 py-1.5 text-center font-mono text-[10px] text-slate-400 dark:border-slate-800">
                          {rIdx + 1}
                        </td>
                        {csvRows[0].map((_, cIdx) => (
                          <td
                            key={cIdx}
                            className="border-b border-r border-slate-100 px-3 py-1.5 text-slate-700 dark:border-slate-800 dark:text-slate-300"
                          >
                            {row[cIdx] ?? ''}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            ) : (
              <pre className="h-full w-full overflow-auto whitespace-pre-wrap break-words rounded-lg border border-slate-200 bg-white p-4 font-mono text-xs leading-relaxed text-slate-800 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100">
                {state.textContent}
              </pre>
            )
          ) : state.kind === 'json' && state.textContent !== null ? (
            <pre className="h-full w-full overflow-auto whitespace-pre-wrap break-words rounded-lg border border-slate-200 bg-white p-4 font-mono text-xs leading-relaxed text-slate-800 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100">
              {viewMode === 'rendered' ? formattedJson : state.textContent}
            </pre>
          ) : state.kind === 'video' && state.objectUrl ? (
            <video
              src={state.objectUrl}
              controls
              className="max-h-full max-w-full rounded-lg bg-black shadow-sm"
            />
          ) : state.kind === 'audio' && state.objectUrl ? (
            <div className="flex w-full max-w-md flex-col items-center gap-4 rounded-2xl border border-slate-200 bg-white p-6 shadow-sm dark:border-slate-700 dark:bg-slate-900">
              <div className="flex h-14 w-14 items-center justify-center rounded-2xl bg-brand-600/10 text-brand-600 dark:bg-brand-500/20 dark:text-blue-300">
                <Music className="h-7 w-7" />
              </div>
              <div className="max-w-full truncate text-sm font-medium text-slate-800 dark:text-slate-100">
                {state.filename}
              </div>
              <audio src={state.objectUrl} controls className="w-full" />
            </div>
          ) : state.kind === 'text' && state.textContent !== null ? (
            <pre className="h-full w-full overflow-auto whitespace-pre-wrap break-words rounded-lg border border-slate-200 bg-white p-4 font-mono text-xs leading-relaxed text-slate-800 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-100">
              {state.textContent}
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
                  {state.filename}（{formatBytes(state.sizeBytes)}）
                </div>
              </div>
              {state.localPath && (
                <button
                  type="button"
                  onClick={() => openLocalFile(state.localPath)}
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
  );
};
