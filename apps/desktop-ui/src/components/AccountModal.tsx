import React, { useEffect, useState } from 'react';
import { Globe, Loader2, ShieldCheck, X } from 'lucide-react';
import type { AccountSummary, AuthType, ProviderPreset, ProxyMode, TlsMode } from '../types';
import { daemonCall } from '../api';

interface Props {
  open: boolean;
  providers: ProviderPreset[];
  editingAccount?: AccountSummary | null;
  onClose: () => void;
  onAdded: () => void;
  onToast: (text: string) => void;
}

export const AccountModal: React.FC<Props> = ({
  open,
  providers,
  editingAccount = null,
  onClose,
  onAdded,
  onToast,
}) => {
  const isEditing = Boolean(editingAccount);
  const [email, setEmail] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [providerId, setProviderId] = useState('qq');
  const [authType, setAuthType] = useState<AuthType>('password');
  const [password, setPassword] = useState('');
  const [passwordSpacesStripped, setPasswordSpacesStripped] = useState(false);
  const [imapHost, setImapHost] = useState('imap.qq.com');
  const [imapPort, setImapPort] = useState(993);
  const [imapTls, setImapTls] = useState<TlsMode>('tls');
  const [smtpHost, setSmtpHost] = useState('smtp.qq.com');
  const [smtpPort, setSmtpPort] = useState(465);
  const [smtpTls, setSmtpTls] = useState<TlsMode>('tls');
  const [proxyMode, setProxyMode] = useState<ProxyMode>('direct');
  const [proxyUrl, setProxyUrl] = useState('socks5://127.0.0.1:7890');
  const [oauthClientId, setOauthClientId] = useState('');
  const [oauthClientSecret, setOauthClientSecret] = useState('');
  const [oauthSessionId, setOauthSessionId] = useState<string | null>(null);
  const [syncDays, setSyncDays] = useState(90);
  const [enabled, setEnabled] = useState(true);
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);

  const selectedPreset = providers.find((p) => p.id === providerId);
  const hasDefaultClientId = Boolean(selectedPreset?.oauth?.default_client_id?.trim());

  useEffect(() => {
    if (!open) return;
    if (editingAccount) {
      setEmail(editingAccount.email);
      setDisplayName(editingAccount.display_name);
      setProviderId(editingAccount.provider_id);
      setAuthType(editingAccount.auth_type);
      setPassword('');
      setPasswordSpacesStripped(false);
      setImapHost(editingAccount.imap_host);
      setImapPort(editingAccount.imap_port);
      setImapTls(editingAccount.imap_tls);
      setSmtpHost(editingAccount.smtp_host);
      setSmtpPort(editingAccount.smtp_port);
      setSmtpTls(editingAccount.smtp_tls);
      setProxyMode(editingAccount.proxy_mode);
      setProxyUrl(editingAccount.proxy_url || 'socks5://127.0.0.1:7890');
      setSyncDays(editingAccount.sync_days);
      setEnabled(editingAccount.enabled);
    } else {
      setEmail('');
      setDisplayName('');
      setPassword('');
      setPasswordSpacesStripped(false);
      setSyncDays(90);
      setEnabled(true);
      setOauthClientSecret('');
      setOauthSessionId(null);
    }
  }, [open, editingAccount]);

  useEffect(() => {
    if (isEditing) return;
    const domain = email.split('@')[1]?.toLowerCase().trim();
    if (!domain) return;
    const match = providers.find((p) => p.domains.some((d) => d.toLowerCase() === domain));
    if (match && match.id !== providerId) {
      applyPreset(match);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [email, isEditing]);

  const applyPreset = (preset: ProviderPreset) => {
    setProviderId(preset.id);
    setImapHost(preset.imap_host);
    setImapPort(preset.imap_port);
    setImapTls(preset.imap_tls);
    setSmtpHost(preset.smtp_host);
    setSmtpPort(preset.smtp_port);
    setSmtpTls(preset.smtp_tls);
    setAuthType(preset.default_auth);
    if (preset.recommend_proxy) {
      setProxyMode('system');
    } else {
      setProxyMode('direct');
    }
  };

  if (!open) return null;

  const handleTest = async () => {
    setTesting(true);
    try {
      const res = await daemonCall<{ ok: boolean; message: string }>('account.test', {
        email,
        provider_id: providerId,
        auth_type: authType,
        imap_host: imapHost,
        imap_port: Number(imapPort),
        imap_tls: imapTls,
        smtp_host: smtpHost,
        smtp_port: Number(smtpPort),
        smtp_tls: smtpTls,
        proxy_mode: proxyMode,
        proxy_url: proxyMode === 'custom' ? proxyUrl : null,
        password: authType === 'password' ? password.replace(/\s+/g, '') : null,
        oauth_session_id: oauthSessionId,
      });
      onToast(res.ok ? `连接成功：${res.message}` : `测试未通过：${res.message}`);
    } catch (e) {
      onToast(`连接测试失败：${String(e)}`);
    } finally {
      setTesting(false);
    }
  };

  const handleStartOAuth = async () => {
    const trimmedClientId = oauthClientId.trim();
    if (!trimmedClientId && !hasDefaultClientId) {
      onToast('请先填写 OAuth Client ID（当前服务商未内置默认应用）');
      return;
    }
    const trimmedClientSecret = oauthClientSecret.trim();
    try {
      const res = await daemonCall<{ session_id: string }>('oauth.start', {
        provider_id: providerId,
        email_hint: email,
        client_id: trimmedClientId,
        client_secret: trimmedClientSecret || null,
        proxy_mode: proxyMode,
        proxy_url: proxyMode === 'custom' ? proxyUrl : null,
      });
      setOauthSessionId(res.session_id);
      onToast('已在系统默认浏览器打开授权页，完成后请点击添加账号');
    } catch (e) {
      onToast(`启动 OAuth 失败：${String(e)}`);
    }
  };

  const handleSave = async () => {
    if (!email.trim()) {
      onToast('请填写邮箱地址');
      return;
    }
    setSaving(true);
    try {
      if (isEditing && editingAccount) {
        await daemonCall('account.update', {
          account_id: editingAccount.id,
          display_name: displayName.trim() || email.trim(),
          proxy_mode: proxyMode,
          proxy_url: proxyMode === 'custom' ? proxyUrl : null,
          sync_days: syncDays,
          enabled,
          password: password.replace(/\s+/g, '') ? password.replace(/\s+/g, '') : null,
        });
        onToast('账号设置已更新');
      } else {
        await daemonCall('account.add', {
          email: email.trim(),
          display_name: displayName.trim() || email.trim(),
          provider_id: providerId,
          auth_type: authType,
          imap_host: imapHost,
          imap_port: Number(imapPort),
          imap_tls: imapTls,
          smtp_host: smtpHost,
          smtp_port: Number(smtpPort),
          smtp_tls: smtpTls,
          proxy_mode: proxyMode,
          proxy_url: proxyMode === 'custom' ? proxyUrl : null,
          sync_days: syncDays,
          password: authType === 'password' ? password.replace(/\s+/g, '') : null,
          oauth_session_id: oauthSessionId,
        });
        onToast('邮箱账号已安全添加到系统凭据库');
      }
      onAdded();
      onClose();
    } catch (e) {
      onToast(`${isEditing ? '更新' : '添加'}失败：${String(e)}`);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-sm">
      <div className="flex max-h-[88vh] w-full max-w-xl flex-col overflow-hidden rounded-2xl glass-modal">
        <div className="flex items-center justify-between border-b border-slate-200 px-5 py-3.5 dark:border-slate-800">
          <div className="text-sm font-semibold">
            {isEditing ? `邮箱设置 · ${editingAccount?.email ?? ''}` : '添加邮箱账号'}
          </div>
          <button onClick={onClose} className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-4 overflow-y-auto px-5 py-4 text-xs">
          {/* Provider chips */}
          <div>
            <div className="mb-1.5 font-medium text-slate-500">选择服务商预设（输入邮箱可自动识别）</div>
            <div className="flex flex-wrap gap-1.5">
              {providers.map((p) => (
                <button
                  key={p.id}
                  onClick={() => applyPreset(p)}
                  className={`rounded-lg border px-2.5 py-1 text-xs font-medium transition ${
                    providerId === p.id
                      ? 'border-brand-500 bg-brand-50 text-brand-700 dark:bg-brand-600/20 dark:text-blue-300'
                      : 'border-slate-200 bg-white text-slate-600 hover:bg-slate-50 dark:border-slate-700 dark:bg-slate-800 dark:text-slate-300'
                  }`}
                >
                  {p.name}
                </button>
              ))}
            </div>
          </div>

          {selectedPreset?.auth_hint && (
            <div className="flex items-start gap-2 rounded-lg bg-blue-50/80 px-3 py-2 text-blue-800 dark:bg-blue-950/40 dark:text-blue-200">
              <ShieldCheck className="mt-0.5 h-3.5 w-3.5 shrink-0" />
              <span>{selectedPreset.auth_hint}</span>
            </div>
          )}

          <div className="grid grid-cols-2 gap-3">
            <label className="block space-y-1">
              <span className="text-slate-500">邮箱地址</span>
              <input
                value={email}
                disabled={isEditing}
                onChange={(e) => setEmail(e.target.value)}
                placeholder="you@163.com"
                className="w-full rounded-lg border border-slate-200 bg-transparent px-3 py-2 text-xs outline-none focus:border-brand-500 disabled:opacity-60 dark:border-slate-700"
              />
            </label>
            <label className="block space-y-1">
              <span className="text-slate-500">显示名称</span>
              <input
                value={displayName}
                onChange={(e) => setDisplayName(e.target.value)}
                placeholder="例如：工作邮箱"
                className="w-full rounded-lg border border-slate-200 bg-transparent px-3 py-2 text-xs outline-none focus:border-brand-500 dark:border-slate-700"
              />
            </label>
          </div>

          {/* Auth mode */}
          {selectedPreset?.supported_auth && selectedPreset.supported_auth.length > 1 && (
            <div className="flex items-center gap-2">
              <span className="text-slate-500">认证方式：</span>
              <button
                onClick={() => setAuthType('password')}
                className={`rounded-md px-2.5 py-1 ${authType === 'password' ? 'bg-slate-900 text-white dark:bg-white dark:text-slate-900' : 'bg-slate-100 text-slate-600 dark:bg-slate-800'}`}
              >
                密码 / 授权码
              </button>
              <button
                onClick={() => setAuthType('oauth2')}
                className={`rounded-md px-2.5 py-1 ${authType === 'oauth2' ? 'bg-slate-900 text-white dark:bg-white dark:text-slate-900' : 'bg-slate-100 text-slate-600 dark:bg-slate-800'}`}
              >
                OAuth 2.0 (浏览器授权)
              </button>
            </div>
          )}

          {authType === 'password' ? (
            <label className="block space-y-1">
              <span className="text-slate-500">
                {isEditing
                  ? '新密码 / 授权码（留空则保留原凭据）'
                  : '密码 / 客户端授权码（加密存入 Windows 凭据库）'}
              </span>
              <input
                type="password"
                value={password}
                onChange={(e) => {
                  const raw = e.target.value;
                  const cleaned = raw.replace(/\s+/g, '');
                  if (cleaned !== raw) {
                    setPasswordSpacesStripped(true);
                    onToast('已自动去除授权码中的空格');
                  }
                  setPassword(cleaned);
                }}
                placeholder={isEditing ? '留空表示不修改' : '请输入 16 位授权码或邮箱密码'}
                className="w-full rounded-lg border border-slate-200 bg-transparent px-3 py-2 text-xs outline-none focus:border-brand-500 dark:border-slate-700"
              />
              <div className="flex items-center justify-between text-[11px]">
                <span className="text-slate-400">
                  提示：粘贴带空格的 16 位授权码（如 Google 应用专用密码）会自动去除空格
                </span>
                {passwordSpacesStripped && (
                  <span className="shrink-0 font-medium text-emerald-600 dark:text-emerald-400">
                    已自动去除空格
                  </span>
                )}
              </div>
            </label>
          ) : (
            <div className="space-y-2 rounded-lg border border-slate-200 p-3 dark:border-slate-700">
              <label className="block space-y-1">
                <span className="text-slate-500">
                  {hasDefaultClientId
                    ? 'OAuth Client ID（自定义应用可选填）'
                    : 'OAuth Client ID（必填，当前未内置默认应用）'}
                </span>
                <input
                  value={oauthClientId}
                  onChange={(e) => setOauthClientId(e.target.value)}
                  placeholder={
                    hasDefaultClientId
                      ? '留空则使用内置默认 Client ID'
                      : '请填写你的 OAuth 2.0 客户端 ID'
                  }
                  className="w-full rounded-lg border border-slate-200 bg-transparent px-3 py-1.5 text-xs outline-none focus:border-brand-500 dark:border-slate-700"
                />
              </label>
              <label className="block space-y-1">
                <span className="text-slate-500">
                  OAuth Client Secret（可选，Google 桌面应用通常需要填写）
                </span>
                <input
                  type="password"
                  value={oauthClientSecret}
                  onChange={(e) => setOauthClientSecret(e.target.value)}
                  placeholder="如需 Client Secret，请粘贴在此处"
                  className="w-full rounded-lg border border-slate-200 bg-transparent px-3 py-1.5 text-xs outline-none focus:border-brand-500 dark:border-slate-700"
                />
              </label>
              <button
                onClick={handleStartOAuth}
                className="inline-flex items-center gap-1.5 rounded-lg bg-brand-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-brand-700"
              >
                <Globe className="h-3.5 w-3.5" />
                拉起系统浏览器进行 OAuth 2.0 授权
              </button>
            </div>
          )}

          {/* IMAP / SMTP */}
          <div className="grid grid-cols-3 gap-2">
            <label className="col-span-2 block space-y-1">
              <span className="text-slate-500">IMAP 服务器</span>
              <input
                value={imapHost}
                onChange={(e) => setImapHost(e.target.value)}
                className="w-full rounded-lg border border-slate-200 bg-transparent px-3 py-1.5 outline-none dark:border-slate-700"
              />
            </label>
            <label className="block space-y-1">
              <span className="text-slate-500">端口</span>
              <input
                type="number"
                value={imapPort}
                onChange={(e) => setImapPort(Number(e.target.value))}
                className="w-full rounded-lg border border-slate-200 bg-transparent px-3 py-1.5 outline-none dark:border-slate-700"
              />
            </label>
            <label className="col-span-2 block space-y-1">
              <span className="text-slate-500">SMTP 服务器</span>
              <input
                value={smtpHost}
                onChange={(e) => setSmtpHost(e.target.value)}
                className="w-full rounded-lg border border-slate-200 bg-transparent px-3 py-1.5 outline-none dark:border-slate-700"
              />
            </label>
            <label className="block space-y-1">
              <span className="text-slate-500">端口</span>
              <input
                type="number"
                value={smtpPort}
                onChange={(e) => setSmtpPort(Number(e.target.value))}
                className="w-full rounded-lg border border-slate-200 bg-transparent px-3 py-1.5 outline-none dark:border-slate-700"
              />
            </label>
          </div>

          {/* Per-account proxy */}
          <div className="space-y-2 rounded-lg bg-slate-50 p-3 dark:bg-slate-800/50">
            <div className="flex items-center justify-between">
              <span className="font-medium text-slate-600 dark:text-slate-300">此账号独立网络代理</span>
              <div className="flex gap-1.5">
                {(['direct', 'system', 'custom'] as ProxyMode[]).map((m) => (
                  <button
                    key={m}
                    onClick={() => setProxyMode(m)}
                    className={`rounded-md px-2 py-0.5 ${proxyMode === m ? 'bg-brand-600 text-white' : 'bg-white text-slate-600 dark:bg-slate-700 dark:text-slate-200'}`}
                  >
                    {m === 'direct' ? '直连' : m === 'system' ? '跟随系统' : '自定义'}
                  </button>
                ))}
              </div>
            </div>
            {proxyMode === 'custom' && (
              <input
                value={proxyUrl}
                onChange={(e) => setProxyUrl(e.target.value)}
                placeholder="socks5://127.0.0.1:7890 或 http://127.0.0.1:7890"
                className="w-full rounded-lg border border-slate-200 bg-white px-3 py-1.5 outline-none dark:border-slate-600 dark:bg-slate-900"
              />
            )}
          </div>

          {/* Per-account sync options */}
          <div className="flex items-center justify-between gap-3 rounded-lg bg-slate-50 p-3 dark:bg-slate-800/50">
            <label className="flex cursor-pointer items-center gap-2 text-slate-700 dark:text-slate-200">
              <input
                type="checkbox"
                checked={enabled}
                onChange={(e) => setEnabled(e.target.checked)}
                className="h-3.5 w-3.5 accent-brand-600"
              />
              <span>启用此邮箱后台同步</span>
            </label>
            <label className="flex items-center gap-2 text-slate-600 dark:text-slate-300">
              <span>同步范围</span>
              <select
                value={syncDays}
                onChange={(e) => setSyncDays(Number(e.target.value))}
                className="rounded-md border border-slate-200 bg-white px-2 py-1 text-xs outline-none dark:border-slate-600 dark:bg-slate-900"
              >
                <option value={30}>最近 30 天</option>
                <option value={90}>最近 90 天</option>
                <option value={365}>最近 1 年</option>
                <option value={0}>全部历史</option>
              </select>
            </label>
          </div>
        </div>

        <div className="flex items-center justify-between border-t border-slate-200 px-5 py-3 dark:border-slate-800">
          <button
            onClick={handleTest}
            disabled={testing}
            className="inline-flex items-center gap-1.5 rounded-lg border border-slate-200 px-3 py-1.5 text-xs font-medium hover:bg-slate-50 dark:border-slate-700 dark:hover:bg-slate-800"
          >
            {testing && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            测试连接
          </button>
          <div className="flex gap-2">
            <button onClick={onClose} className="rounded-lg px-3 py-1.5 text-xs text-slate-500 hover:bg-slate-100 dark:hover:bg-slate-800">
              取消
            </button>
            <button
              onClick={handleSave}
              disabled={saving}
              className="rounded-lg bg-brand-600 px-4 py-1.5 text-xs font-semibold text-white hover:bg-brand-700 disabled:opacity-50"
            >
              {saving ? '保存中…' : isEditing ? '保存修改' : '添加账号'}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
