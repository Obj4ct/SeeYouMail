import React, { useEffect, useState } from 'react';
import { Activity, Bell, FileDown, HardDrive, Pencil, RefreshCw, Trash2, X } from 'lucide-react';
import pkg from '../../package.json';
import type { AccountSummary, AppConfig, DaemonStatus } from '../types';
import {
  daemonCall,
  exportDiagnosticLogs,
  formatBytes,
  getDaemonStatus,
  pickFolder,
  revealInExplorer,
  setCustomDataDir,
} from '../api';

interface Props {
  open: boolean;
  config: AppConfig;
  accounts: AccountSummary[];
  onEditAccount: (acc: AccountSummary) => void;
  onRemoveAccount: (acc: AccountSummary) => void;
  dataDir: string;
  portable: boolean;
  glassStyle: 'white-flow' | 'aurora' | 'minimal';
  onGlassStyleChange: (style: 'white-flow' | 'aurora' | 'minimal') => void;
  glassIntensity: number;
  onGlassIntensityChange: (val: number) => void;
  floatingRail: boolean;
  onFloatingRailChange: (floating: boolean) => void;
  autoMarkReadSecs: number;
  onAutoMarkReadSecsChange: (secs: number) => void;
  onClose: () => void;
  onConfigSaved: (cfg: AppConfig) => void;
  onThemePreview: (theme: AppConfig['theme']) => void;
  onToast: (text: string) => void;
}

export const SettingsModal: React.FC<Props> = ({
  open,
  config,
  accounts,
  onEditAccount,
  onRemoveAccount,
  dataDir,
  portable,
  glassStyle,
  onGlassStyleChange,
  glassIntensity,
  onGlassIntensityChange,
  floatingRail,
  onFloatingRailChange,
  autoMarkReadSecs,
  onAutoMarkReadSecsChange,
  onClose,
  onConfigSaved,
  onThemePreview,
  onToast,
}) => {
  const [draft, setDraft] = useState<AppConfig>(config);
  const [status, setStatus] = useState<DaemonStatus | null>(null);
  const [checking, setChecking] = useState(false);
  const [displayDataDir, setDisplayDataDir] = useState(dataDir);
  const initialThemeRef = React.useRef<AppConfig['theme']>(config.theme);

  useEffect(() => {
    if (!open) return;
    setDraft(config);
    setDisplayDataDir(dataDir);
    initialThemeRef.current = config.theme;
    getDaemonStatus().then(setStatus);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const handlePickDataDir = async () => {
    try {
      const chosen = await pickFolder('选择 SeeYouMail（思邮）新的数据存储目录');
      if (!chosen) return;
      await setCustomDataDir(chosen);
      setDisplayDataDir(chosen);
      onToast('已更改数据目录，重启思邮后生效');
    } catch (e) {
      onToast(`更改目录失败：${String(e)}`);
    }
  };

  if (!open) return null;

  const handleSave = async () => {
    try {
      const payload: AppConfig = {
        ...draft,
        glass_style: glassStyle,
        glass_intensity: glassIntensity,
      };
      const saved = await daemonCall<AppConfig>('config.update', payload);
      onConfigSaved(saved);
      onToast('设置已保存并生效');
      onClose();
    } catch (e) {
      onToast(`保存失败：${String(e)}`);
    }
  };

  const handleTestNotify = async () => {
    try {
      await daemonCall<AppConfig>('config.update', {
        ...draft,
        glass_style: glassStyle,
        glass_intensity: glassIntensity,
      });
      await daemonCall('notify.test');
      onToast('已发送测试通知卡片');
    } catch (e) {
      onToast(`发送测试通知失败：${String(e)}`);
    }
  };

  const handleCheckUpdate = async () => {
    setChecking(true);
    try {
      const res = await daemonCall<{ has_update: boolean; latest_version?: string }>(
        'update.check'
      );
      onToast(
        res.has_update
          ? `发现新版本：v${res.latest_version}`
          : '当前已是最新版本'
      );
    } catch (e) {
      onToast(`检查更新失败：${String(e)}`);
    } finally {
      setChecking(false);
    }
  };

  const handleExportLogs = async () => {
    try {
      const dir = await pickFolder('选择诊断日志包 (.zip) 的保存目录');
      if (!dir) return;
      const zipPath = await exportDiagnosticLogs(dir);
      onToast(`已导出诊断日志：${zipPath}`);
      await revealInExplorer(zipPath);
    } catch (e) {
      onToast(`导出日志失败：${String(e)}`);
    }
  };

  const handleCancel = () => {
    onThemePreview(initialThemeRef.current);
    onClose();
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-sm">
      <div className="flex max-h-[88vh] w-full max-w-lg flex-col overflow-hidden rounded-2xl glass-modal">
        <div className="flex items-center justify-between border-b border-slate-200 px-5 py-3.5 dark:border-slate-800">
          <div className="text-sm font-semibold">全局设置与性能监控</div>
          <button onClick={handleCancel} className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-4 overflow-y-auto px-5 py-4 text-xs">
          {/* Live Daemon Memory Card */}
          <div className="rounded-xl border border-emerald-200/70 bg-emerald-50/70 p-3.5 dark:border-emerald-900/40 dark:bg-emerald-950/30">
            <div className="mb-2 flex items-center gap-2 font-semibold text-emerald-800 dark:text-emerald-300">
              <Activity className="h-4 w-4" />
              <span>后台微守护进程实时状态</span>
            </div>
            <div className="grid grid-cols-3 gap-2 text-emerald-900 dark:text-emerald-200">
              <div>
                <div className="text-[11px] opacity-70">私有内存</div>
                <div className="font-mono text-sm font-bold">
                  {status ? formatBytes(status.private_bytes) : '—'}
                </div>
              </div>
              <div>
                <div className="text-[11px] opacity-70">工作集 (WS)</div>
                <div className="font-mono text-sm font-bold">
                  {status ? formatBytes(status.working_set_bytes) : '—'}
                </div>
              </div>
              <div>
                <div className="text-[11px] opacity-70">PID / 模式</div>
                <div className="font-mono text-sm font-bold">
                  {status ? `${status.pid}` : '—'} {portable ? '(便携)' : '(标准)'}
                </div>
              </div>
            </div>
          </div>

          <div className="space-y-2">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">界面玻璃风格（点击即刻切换）</div>
              <div className="text-slate-600 dark:text-slate-300">默认推荐纯净「白色流光玻璃」，也可切换极光或极简</div>
            </div>
            <div className="grid grid-cols-3 gap-2">
              {(
                [
                  ['white-flow', '玻璃边框 · 纯色内页'],
                  ['aurora', '极光全玻璃'],
                  ['minimal', '极简纯色'],
                ] as const
              ).map(([id, label]) => (
                <button
                  key={id}
                  onClick={() => onGlassStyleChange(id)}
                  className={`rounded-xl border px-2.5 py-2 text-xs font-medium transition ${
                    glassStyle === id
                      ? 'border-brand-600 bg-brand-50 text-brand-700 shadow-sm dark:bg-brand-600/25 dark:text-blue-200'
                      : 'border-slate-300/80 bg-white/75 text-slate-700 hover:bg-white dark:border-white/15 dark:bg-slate-800/70 dark:text-slate-200'
                  }`}
                >
                  {label}
                </button>
              ))}
            </div>
            <div className="pt-1">
              <div className="mb-1 flex items-center justify-between text-[11px] text-slate-600 dark:text-slate-300">
                <span>四周原生玻璃透明度 / 磨砂浓度</span>
                <span className="font-mono font-semibold text-slate-900 dark:text-white">
                  {glassIntensity}%
                </span>
              </div>
              <input
                type="range"
                min={0}
                max={100}
                step={1}
                value={glassIntensity}
                onChange={(e) => onGlassIntensityChange(Number(e.target.value))}
                className="h-1.5 w-full cursor-pointer appearance-none rounded-full bg-slate-200 accent-brand-600 dark:bg-slate-700"
              />
              <div className="mt-1 flex justify-between text-[10px] text-slate-400">
                <span>水晶全透明（透出桌面）</span>
                <span>均衡磨砂</span>
                <span>浓郁玻璃</span>
              </div>
            </div>
          </div>

          <div className="flex items-center justify-between">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">外观主题</div>
              <div className="text-slate-600 dark:text-slate-300">支持 Windows 11 原生云母 (Mica) 质感</div>
            </div>
            <select
              value={draft.theme}
              onChange={(e) => {
                const nextTheme = e.target.value as AppConfig['theme'];
                setDraft({ ...draft, theme: nextTheme });
                onThemePreview(nextTheme);
              }}
              className="rounded-lg border border-slate-300/80 bg-white/80 px-2.5 py-1.5 text-slate-900 outline-none dark:border-white/15 dark:bg-slate-800/80 dark:text-slate-100"
            >
              <option value="system">跟随系统</option>
              <option value="light">浅色模式</option>
              <option value="dark">深色模式</option>
            </select>
          </div>

          <div className="flex items-center justify-between">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">右下角通知卡片</div>
              <div className="text-slate-600 dark:text-slate-300">原生低内存渲染，自动匹配当前主题与玻璃风格</div>
            </div>
            <button
              type="button"
              onClick={handleTestNotify}
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300/80 bg-white/80 px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-white dark:border-white/15 dark:bg-slate-800/80 dark:text-slate-100"
            >
              <Bell className="h-3.5 w-3.5" />
              发送测试通知
            </button>
          </div>

          <div className="flex items-center justify-between">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">关闭窗口后释放 UI 内存</div>
              <div className="text-slate-600 dark:text-slate-300">宽限期满后彻底退出 WebView2，内存归零</div>
            </div>
            <select
              value={draft.close_grace_secs}
              onChange={(e) => setDraft({ ...draft, close_grace_secs: Number(e.target.value) })}
              className="rounded-lg border border-slate-300/80 bg-white/80 px-2.5 py-1.5 text-slate-900 outline-none dark:border-white/15 dark:bg-slate-800/80 dark:text-slate-100"
            >
              <option value={0}>立即释放 (0 秒)</option>
              <option value={30}>推荐平衡 (30 秒)</option>
              <option value={120}>高频使用 (2 分钟)</option>
              <option value={-1}>仅最小化不销毁（不推荐）</option>
            </select>
          </div>

          <div className="flex items-center justify-between">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">发信撤回缓冲时间</div>
              <div className="text-slate-600 dark:text-slate-300">点击发送后可在此时间内一键撤销</div>
            </div>
            <select
              value={draft.undo_send_secs}
              onChange={(e) => setDraft({ ...draft, undo_send_secs: Number(e.target.value) })}
              className="rounded-lg border border-slate-300/80 bg-white/80 px-2.5 py-1.5 text-slate-900 outline-none dark:border-white/15 dark:bg-slate-800/80 dark:text-slate-100"
            >
              <option value={0}>关闭撤回 (0 秒)</option>
              <option value={5}>推荐 (5 秒)</option>
              <option value={10}>充裕 (10 秒)</option>
            </select>
          </div>

          <div className="flex items-center justify-between">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">打开邮件后自动标为已读</div>
              <div className="text-slate-600 dark:text-slate-300">选中未读邮件停留指定时长后自动标记为已读</div>
            </div>
            <select
              value={autoMarkReadSecs}
              onChange={(e) => onAutoMarkReadSecsChange(Number(e.target.value))}
              className="rounded-lg border border-slate-300/80 bg-white/80 px-2.5 py-1.5 text-slate-900 outline-none dark:border-white/15 dark:bg-slate-800/80 dark:text-slate-100"
            >
              <option value={0}>立即标为已读 (0 秒)</option>
              <option value={1}>1 秒后</option>
              <option value={2}>2 秒后</option>
              <option value={3}>3 秒后</option>
              <option value={5}>5 秒后</option>
              <option value={-1}>从不（仅手动标记）</option>
            </select>
          </div>

          <div className="space-y-2 rounded-xl border border-slate-200/80 bg-white/50 p-3 dark:border-white/10 dark:bg-white/[0.03]">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">
                新邮件接收模式（保存后立即生效）
              </div>
              <div className="text-[11px] text-slate-500 dark:text-slate-400">
                不同模式在通知速度、代理稳定性与耗电之间各有取舍，请按需选择：
              </div>
            </div>
            <div className="grid grid-cols-1 gap-2">
              {(
                [
                  {
                    value: 'poll_30',
                    title: '快速响应（每 30 秒轮询）',
                    badge: '默认推荐',
                    pros: '延迟 ≤ 30 秒，改动稳定，不惧代理断线和国内邮箱限制，本机 CPU/内存几乎无感',
                    cons: '略微增加 TLS 握手与代理流量，极少数严格邮箱可能偶发限流',
                  },
                  {
                    value: 'idle_push',
                    title: '实时推送（IMAP IDLE + 3 分钟兜底）',
                    badge: '秒弹验证码',
                    pros: '新邮件 / 验证码 1～2 秒秒弹，平时不反复登录，Gmail / Outlook 体验最佳',
                    cons: '依赖代理长连接稳定性（休眠/切网可能断线，已内置自动重连）；仅推送收件箱，其他文件夹仍每 3 分钟兜底；部分国内邮箱可能限制长连接数',
                  },
                  {
                    value: 'poll_180',
                    title: '省电均衡（每 3 分钟轮询）',
                    badge: '最省电',
                    pros: '最省电、最省流量，风控风险最低，适合笔记本电池模式或低频查看',
                    cons: '新邮件和验证码最长可能需要等待约 3 分钟',
                  },
                ] as const
              ).map((opt) => {
                const active = (draft.sync_mode ?? 'poll_30') === opt.value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    onClick={() => setDraft({ ...draft, sync_mode: opt.value })}
                    className={`rounded-xl border p-2.5 text-left transition ${
                      active
                        ? 'border-brand-500 bg-blue-50/80 ring-1 ring-brand-500/30 dark:border-blue-400 dark:bg-blue-950/50'
                        : 'border-slate-200/80 bg-white/70 hover:bg-slate-50 dark:border-white/10 dark:bg-slate-900/50 dark:hover:bg-white/[0.06]'
                    }`}
                  >
                    <div className="flex items-center gap-2">
                      <span
                        className={`h-3 w-3 shrink-0 rounded-full border-2 ${
                          active
                            ? 'border-brand-600 bg-brand-600 shadow-[inset_0_0_0_2px_white]'
                            : 'border-slate-300 dark:border-slate-600'
                        }`}
                      />
                      <span className="font-semibold text-slate-900 dark:text-slate-100">
                        {opt.title}
                      </span>
                      <span className="rounded bg-slate-200/80 px-1.5 py-0.5 text-[10px] font-medium text-slate-600 dark:bg-white/10 dark:text-slate-300">
                        {opt.badge}
                      </span>
                    </div>
                    <div className="mt-1.5 space-y-0.5 pl-5 text-[11px] leading-relaxed">
                      <div className="text-emerald-700 dark:text-emerald-300">
                        优点：{opt.pros}
                      </div>
                      <div className="text-amber-700 dark:text-amber-300">
                        缺点：{opt.cons}
                      </div>
                    </div>
                  </button>
                );
              })}
            </div>
          </div>

          <label className="flex items-center justify-between">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">收到验证码自动复制</div>
              <div className="text-slate-600 dark:text-slate-300">默认关闭，防止覆盖当前剪贴板</div>
            </div>
            <input
              type="checkbox"
              checked={draft.auto_copy_otp}
              onChange={(e) => setDraft({ ...draft, auto_copy_otp: e.target.checked })}
              className="h-4 w-4 accent-brand-600"
            />
          </label>

          <label className="flex items-center justify-between">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">悬浮菜单栏模式</div>
              <div className="text-slate-600 dark:text-slate-300">收起为极简图标栏，新邮件以数字角标提醒</div>
            </div>
            <input
              type="checkbox"
              checked={floatingRail}
              onChange={(e) => onFloatingRailChange(e.target.checked)}
              className="h-4 w-4 accent-brand-600"
            />
          </label>

          <label className="flex items-center justify-between">
            <div>
              <div className="font-semibold text-slate-900 dark:text-slate-100">开机静默自启到托盘</div>
              <div className="text-slate-600 dark:text-slate-300">仅启动 2–5 MB 守护进程，绝不拉起 WebView2</div>
            </div>
            <input
              type="checkbox"
              checked={draft.autostart}
              onChange={(e) => setDraft({ ...draft, autostart: e.target.checked })}
              className="h-4 w-4 accent-brand-600"
            />
          </label>

          {/* Managed Accounts */}
          {accounts.length > 0 && (
            <div className="space-y-1.5">
              <div className="font-semibold text-slate-900 dark:text-slate-100">已添加账号</div>
              <div className="divide-y divide-slate-200/70 overflow-hidden rounded-xl border border-slate-200/80 bg-white/70 dark:divide-white/10 dark:border-white/10 dark:bg-slate-800/50">
                {accounts.map((acc) => (
                  <div key={acc.id} className="flex items-center justify-between gap-2 px-3 py-2">
                    <div className="min-w-0">
                      <div className="truncate font-medium text-slate-900 dark:text-slate-100">
                        {acc.display_name || acc.email}
                      </div>
                      <div className="truncate text-[11px] text-slate-500 dark:text-slate-400">
                        {acc.email}
                      </div>
                    </div>
                    <div className="flex shrink-0 items-center gap-1.5">
                      <button
                        onClick={() => onEditAccount(acc)}
                        className="inline-flex items-center gap-1 rounded-lg border border-slate-200 bg-white/80 px-2 py-1 text-[11px] font-medium text-slate-700 transition hover:bg-white dark:border-white/15 dark:bg-slate-700 dark:text-slate-100"
                      >
                        <Pencil className="h-3 w-3" />
                        编辑
                      </button>
                      <button
                        onClick={() => onRemoveAccount(acc)}
                        className="inline-flex items-center gap-1 rounded-lg border border-rose-200 bg-rose-50 px-2 py-1 text-[11px] font-medium text-rose-600 transition hover:bg-rose-100 dark:border-rose-900/50 dark:bg-rose-950/40 dark:text-rose-300"
                      >
                        <Trash2 className="h-3 w-3" />
                        删除
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}

          <div className="flex items-center justify-between gap-2 rounded-lg border border-slate-200/80 bg-white/70 px-3 py-2 text-slate-600 dark:border-white/10 dark:bg-slate-800/50 dark:text-slate-300">
            <div className="flex min-w-0 items-center gap-2">
              <HardDrive className="h-3.5 w-3.5 shrink-0" />
              <span className="truncate" title={displayDataDir}>数据目录：{displayDataDir}</span>
            </div>
            <div className="flex shrink-0 items-center gap-1.5">
              <button
                onClick={() => revealInExplorer(displayDataDir)}
                className="rounded-md border border-slate-300/80 bg-white/80 px-2 py-0.5 text-[11px] font-medium text-slate-700 hover:bg-white dark:border-slate-600 dark:bg-slate-700 dark:text-slate-200"
              >
                打开
              </button>
              {!portable && (
                <button
                  onClick={handlePickDataDir}
                  className="rounded-md bg-brand-600 px-2 py-0.5 text-[11px] font-medium text-white hover:bg-brand-700"
                >
                  更改…
                </button>
              )}
            </div>
          </div>
        </div>

        <div className="flex items-center justify-between border-t border-slate-200/80 px-5 py-3 dark:border-slate-800">
          <div className="flex items-center gap-2">
            <button
              onClick={handleCheckUpdate}
              disabled={checking}
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300/80 bg-white/80 px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-white dark:border-slate-700 dark:bg-slate-800 dark:text-slate-100"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${checking ? 'animate-spin' : ''}`} />
              <span>检查更新</span>
              <span className="rounded bg-slate-200/80 px-1.5 py-0.5 font-mono text-[10px] font-medium text-slate-600 dark:bg-white/10 dark:text-slate-300">
                v{pkg.version}
              </span>
            </button>
            <button
              onClick={handleExportLogs}
              title="打包导出脱敏后的运行日志与环境信息（不含任何密码或授权码）"
              className="inline-flex items-center gap-1.5 rounded-lg border border-slate-300/80 bg-white/80 px-3 py-1.5 text-xs font-medium text-slate-800 hover:bg-white dark:border-slate-700 dark:bg-slate-800 dark:text-slate-100"
            >
              <FileDown className="h-3.5 w-3.5" />
              导出日志
            </button>
          </div>
          <div className="flex gap-2">
            <button onClick={handleCancel} className="rounded-lg px-3 py-1.5 text-xs font-medium text-slate-600 hover:bg-slate-900/5 dark:text-slate-300 dark:hover:bg-slate-800">
              取消
            </button>
            <button
              onClick={handleSave}
              className="rounded-lg bg-brand-600 px-4 py-1.5 text-xs font-semibold text-white hover:bg-brand-700"
            >
              保存设置
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
