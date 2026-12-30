using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;

namespace SeeYouMailSetup
{
    internal static class Program
    {
        public const string AppName = "SeeYouMail思邮";
        public const string AppVersion = "1.0.0";
        public const string MainExe = "seeyoumail-ui.exe";
        public const string DaemonExe = "seeyoumail-daemon.exe";
        public const string UninstRegKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\SeeYouMail";
        public const string RunRegKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
        public const string AppRegKey = @"Software\SeeYouMail";

        [STAThread]
        static void Main(string[] args)
        {
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);

            if (args.Length > 0 && string.Equals(args[0], "/uninstall", StringComparison.OrdinalIgnoreCase))
            {
                RunUninstall();
                return;
            }

            Application.Run(new SetupForm());
        }

        private static void RunUninstall()
        {
            var confirm = MessageBox.Show(
                "确定要卸载 " + AppName + " 吗？\n\n（你的本地邮件与配置数据默认保留，不会误删。）",
                "卸载 " + AppName,
                MessageBoxButtons.YesNo,
                MessageBoxIcon.Question
            );
            if (confirm != DialogResult.Yes) return;

            KillRunningProcesses();
            string installDir = AppDomain.CurrentDomain.BaseDirectory.TrimEnd('\\');
            try
            {
                using (var key = Registry.CurrentUser.OpenSubKey(AppRegKey))
                {
                    if (key != null)
                    {
                        var val = key.GetValue("InstallDir") as string;
                        if (!string.IsNullOrEmpty(val)) installDir = val;
                    }
                }
            }
            catch { }

            try
            {
                using (var run = Registry.CurrentUser.OpenSubKey(RunRegKey, true))
                {
                    if (run != null) run.DeleteValue("SeeYouMail", false);
                }
            }
            catch { }
            try { Registry.CurrentUser.DeleteSubKeyTree(UninstRegKey, false); } catch { }
            try { Registry.CurrentUser.DeleteSubKeyTree(AppRegKey, false); } catch { }

            string desktopLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), AppName + ".lnk");
            string startMenuDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), AppName);
            try { if (File.Exists(desktopLnk)) File.Delete(desktopLnk); } catch { }
            try { if (Directory.Exists(startMenuDir)) Directory.Delete(startMenuDir, true); } catch { }

            // Schedule folder cleanup after this exe exits
            string cmd = string.Format(
                "/c timeout /t 2 /nobreak >nul & attrib -h -s \"{0}\\{1}\" >nul 2>&1 & rmdir /s /q \"{0}\"",
                installDir, DaemonExe
            );
            Process.Start(new ProcessStartInfo("cmd.exe", cmd)
            {
                CreateNoWindow = true,
                WindowStyle = ProcessWindowStyle.Hidden,
                UseShellExecute = false
            });

            MessageBox.Show(AppName + " 已卸载。", "卸载完成", MessageBoxButtons.OK, MessageBoxIcon.Information);
        }

        public static void KillRunningProcesses()
        {
            foreach (var name in new[] { "seeyoumail-ui", "seeyoumail-daemon" })
            {
                try
                {
                    foreach (var p in Process.GetProcessesByName(name))
                    {
                        try { p.Kill(); p.WaitForExit(3000); } catch { }
                    }
                }
                catch { }
            }
        }

        public static void CreateShortcut(string shortcutPath, string targetPath, string iconPath, string arguments, string description)
        {
            Type shellType = Type.GetTypeFromProgID("WScript.Shell");
            if (shellType == null) return;
            object shell = Activator.CreateInstance(shellType);
            object shortcut = shellType.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, shell, new object[] { shortcutPath });
            Type scType = shortcut.GetType();
            scType.InvokeMember("TargetPath", BindingFlags.SetProperty, null, shortcut, new object[] { targetPath });
            scType.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, shortcut, new object[] { Path.GetDirectoryName(targetPath) });
            if (!string.IsNullOrEmpty(iconPath) && File.Exists(iconPath))
            {
                scType.InvokeMember("IconLocation", BindingFlags.SetProperty, null, shortcut, new object[] { iconPath + ",0" });
            }
            if (!string.IsNullOrEmpty(arguments))
            {
                scType.InvokeMember("Arguments", BindingFlags.SetProperty, null, shortcut, new object[] { arguments });
            }
            if (!string.IsNullOrEmpty(description))
            {
                scType.InvokeMember("Description", BindingFlags.SetProperty, null, shortcut, new object[] { description });
            }
            scType.InvokeMember("Save", BindingFlags.InvokeMethod, null, shortcut, null);
            Marshal.FinalReleaseComObject(shortcut);
            Marshal.FinalReleaseComObject(shell);
        }
    }

    internal sealed class SetupForm : Form
    {
        private readonly TextBox _dirBox;
        private readonly Button _browseBtn;
        private readonly CheckBox _desktopChk;
        private readonly CheckBox _autostartChk;
        private readonly CheckBox _launchChk;
        private readonly ProgressBar _progress;
        private readonly Label _statusLbl;
        private readonly Button _installBtn;
        private readonly Button _cancelBtn;
        private bool _installed;
        private string _installedMainExe;

        public SetupForm()
        {
            Text = Program.AppName + " v" + Program.AppVersion + " 安装程序";
            ClientSize = new Size(490, 320);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = Color.FromArgb(248, 250, 252);
            Font = new Font("Microsoft YaHei UI", 9f);

            try { Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath); } catch { }

            var header = new Panel
            {
                Dock = DockStyle.Top,
                Height = 76,
                BackColor = Color.White
            };
            header.Paint += (s, e) =>
            {
                using (var pen = new Pen(Color.FromArgb(226, 232, 240)))
                    e.Graphics.DrawLine(pen, 0, header.Height - 1, header.Width, header.Height - 1);
            };

            var title = new Label
            {
                Text = "安装 " + Program.AppName,
                Font = new Font("Microsoft YaHei UI", 14f, FontStyle.Bold),
                ForeColor = Color.FromArgb(15, 23, 42),
                Location = new Point(24, 16),
                AutoSize = true
            };
            var subtitle = new Label
            {
                Text = "轻量、纯净、低内存桌面邮箱客户端  ·  v" + Program.AppVersion,
                ForeColor = Color.FromArgb(100, 116, 139),
                Location = new Point(25, 46),
                AutoSize = true
            };
            header.Controls.Add(title);
            header.Controls.Add(subtitle);
            Controls.Add(header);

            var dirLabel = new Label
            {
                Text = "安装位置：",
                ForeColor = Color.FromArgb(51, 65, 85),
                Location = new Point(24, 96),
                AutoSize = true
            };
            Controls.Add(dirLabel);

            string defaultDir = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "Programs",
                "SeeYouMail"
            );
            _dirBox = new TextBox
            {
                Text = defaultDir,
                Location = new Point(24, 120),
                Width = 356,
                Font = new Font("Microsoft YaHei UI", 9f)
            };
            Controls.Add(_dirBox);

            _browseBtn = new Button
            {
                Text = "浏览…",
                Location = new Point(388, 118),
                Width = 78,
                Height = 27
            };
            _browseBtn.Click += (s, e) =>
            {
                using (var dlg = new FolderBrowserDialog())
                {
                    dlg.Description = "选择 " + Program.AppName + " 安装目录";
                    dlg.SelectedPath = _dirBox.Text;
                    if (dlg.ShowDialog() == DialogResult.OK && !string.IsNullOrWhiteSpace(dlg.SelectedPath))
                    {
                        _dirBox.Text = dlg.SelectedPath;
                    }
                }
            };
            Controls.Add(_browseBtn);

            _desktopChk = new CheckBox
            {
                Text = "创建桌面快捷方式（唯一入口：SeeYouMail思邮）",
                Checked = true,
                Location = new Point(24, 158),
                AutoSize = true,
                ForeColor = Color.FromArgb(30, 41, 59)
            };
            Controls.Add(_desktopChk);

            _autostartChk = new CheckBox
            {
                Text = "开机自动后台静默同步新邮件与验证码",
                Checked = true,
                Location = new Point(24, 184),
                AutoSize = true,
                ForeColor = Color.FromArgb(30, 41, 59)
            };
            Controls.Add(_autostartChk);

            _launchChk = new CheckBox
            {
                Text = "安装完成后立即启动 " + Program.AppName,
                Checked = true,
                Location = new Point(24, 210),
                AutoSize = true,
                ForeColor = Color.FromArgb(37, 99, 235)
            };
            Controls.Add(_launchChk);

            _statusLbl = new Label
            {
                Text = "提示：安装后只需打开「SeeYouMail思邮」图标，后台组件会自动运行。",
                ForeColor = Color.FromArgb(100, 116, 139),
                Location = new Point(24, 240),
                Width = 442,
                AutoSize = false,
                Height = 18
            };
            Controls.Add(_statusLbl);

            _progress = new ProgressBar
            {
                Location = new Point(24, 262),
                Width = 442,
                Height = 8,
                Style = ProgressBarStyle.Continuous,
                Visible = false
            };
            Controls.Add(_progress);

            _installBtn = new Button
            {
                Text = "立即安装",
                Location = new Point(282, 278),
                Width = 96,
                Height = 32,
                BackColor = Color.FromArgb(37, 99, 235),
                ForeColor = Color.White,
                FlatStyle = FlatStyle.Flat
            };
            _installBtn.FlatAppearance.BorderSize = 0;
            _installBtn.Click += async (s, e) => await OnInstallClick();
            Controls.Add(_installBtn);

            _cancelBtn = new Button
            {
                Text = "取消",
                Location = new Point(388, 278),
                Width = 78,
                Height = 32
            };
            _cancelBtn.Click += (s, e) => Close();
            Controls.Add(_cancelBtn);
        }

        private async Task OnInstallClick()
        {
            if (_installed)
            {
                if (_launchChk.Checked && !string.IsNullOrEmpty(_installedMainExe) && File.Exists(_installedMainExe))
                {
                    Process.Start(new ProcessStartInfo(_installedMainExe)
                    {
                        WorkingDirectory = Path.GetDirectoryName(_installedMainExe),
                        UseShellExecute = true
                    });
                }
                Close();
                return;
            }

            string installDir = _dirBox.Text.Trim();
            if (string.IsNullOrEmpty(installDir))
            {
                MessageBox.Show("请选择有效的安装目录。", Program.AppName, MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }

            bool createDesktop = _desktopChk.Checked;
            bool enableAutostart = _autostartChk.Checked;

            _installBtn.Enabled = false;
            _browseBtn.Enabled = false;
            _dirBox.Enabled = false;
            _desktopChk.Enabled = false;
            _autostartChk.Enabled = false;
            _progress.Visible = true;
            _progress.Value = 15;
            _statusLbl.Text = "正在关闭旧版本进程…";

            try
            {
                await Task.Run(() =>
                {
                    Program.KillRunningProcesses();
                    Directory.CreateDirectory(installDir);

                    Invoke((Action)(() =>
                    {
                        _progress.Value = 40;
                        _statusLbl.Text = "正在释放程序文件…";
                    }));

                    var asm = Assembly.GetExecutingAssembly();
                    using (var stream = asm.GetManifestResourceStream("payload.zip"))
                    {
                        if (stream == null)
                            throw new InvalidOperationException("安装包内嵌资源 payload.zip 缺失。");
                        using (var archive = new ZipArchive(stream, ZipArchiveMode.Read))
                        {
                            foreach (var entry in archive.Entries)
                            {
                                if (string.IsNullOrEmpty(entry.Name)) continue;
                                string destPath = Path.Combine(installDir, entry.FullName);
                                string destFolder = Path.GetDirectoryName(destPath);
                                if (!string.IsNullOrEmpty(destFolder)) Directory.CreateDirectory(destFolder);
                                if (File.Exists(destPath))
                                {
                                    try { File.SetAttributes(destPath, FileAttributes.Normal); } catch { }
                                }
                                entry.ExtractToFile(destPath, true);
                            }
                        }
                    }

                    // Copy self as uninstaller
                    string uninstExe = Path.Combine(installDir, "Uninstall.exe");
                    if (File.Exists(uninstExe))
                    {
                        try { File.SetAttributes(uninstExe, FileAttributes.Normal); } catch { }
                    }
                    File.Copy(Application.ExecutablePath, uninstExe, true);

                    // Hide daemon executable so users never face a 2-exe choice
                    string daemonPath = Path.Combine(installDir, Program.DaemonExe);
                    if (File.Exists(daemonPath))
                    {
                        try { File.SetAttributes(daemonPath, FileAttributes.Hidden); } catch { }
                    }
                    // Hide uninstaller in folder too (accessible from Start Menu / Control Panel)
                    if (File.Exists(uninstExe))
                    {
                        try { File.SetAttributes(uninstExe, FileAttributes.Hidden); } catch { }
                    }

                    Invoke((Action)(() =>
                    {
                        _progress.Value = 78;
                        _statusLbl.Text = "正在创建快捷方式与卸载信息…";
                    }));

                    string mainPath = Path.Combine(installDir, Program.MainExe);
                    string iconPath = Path.Combine(installDir, "icon.ico");

                    if (createDesktop)
                    {
                        string desktopLnk = Path.Combine(
                            Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),
                            Program.AppName + ".lnk"
                        );
                        Program.CreateShortcut(desktopLnk, mainPath, iconPath, "", Program.AppName);
                    }

                    string startMenuDir = Path.Combine(
                        Environment.GetFolderPath(Environment.SpecialFolder.Programs),
                        Program.AppName
                    );
                    Directory.CreateDirectory(startMenuDir);
                    Program.CreateShortcut(
                        Path.Combine(startMenuDir, Program.AppName + ".lnk"),
                        mainPath,
                        iconPath,
                        "",
                        Program.AppName
                    );
                    Program.CreateShortcut(
                        Path.Combine(startMenuDir, "卸载 " + Program.AppName + ".lnk"),
                        uninstExe,
                        iconPath,
                        "/uninstall",
                        "卸载 " + Program.AppName
                    );

                    using (var appKey = Registry.CurrentUser.CreateSubKey(Program.AppRegKey))
                    {
                        if (appKey != null) appKey.SetValue("InstallDir", installDir);
                    }
                    using (var uninstKey = Registry.CurrentUser.CreateSubKey(Program.UninstRegKey))
                    {
                        if (uninstKey != null)
                        {
                            uninstKey.SetValue("DisplayName", Program.AppName);
                            uninstKey.SetValue("DisplayVersion", Program.AppVersion);
                            uninstKey.SetValue("Publisher", Program.AppName);
                            uninstKey.SetValue("DisplayIcon", iconPath);
                            uninstKey.SetValue("InstallLocation", installDir);
                            uninstKey.SetValue("UninstallString", "\"" + uninstExe + "\" /uninstall");
                            uninstKey.SetValue("NoModify", 1, RegistryValueKind.DWord);
                            uninstKey.SetValue("NoRepair", 1, RegistryValueKind.DWord);
                        }
                    }

                    using (var runKey = Registry.CurrentUser.CreateSubKey(Program.RunRegKey))
                    {
                        if (runKey != null)
                        {
                            if (enableAutostart)
                                runKey.SetValue("SeeYouMail", "\"" + daemonPath + "\" --silent");
                            else
                                runKey.DeleteValue("SeeYouMail", false);
                        }
                    }

                    _installedMainExe = mainPath;
                });

                _installed = true;
                _progress.Value = 100;
                _statusLbl.ForeColor = Color.FromArgb(22, 163, 74);
                _statusLbl.Text = "安装完成！日常只需点击桌面或开始菜单中的「SeeYouMail思邮」即可。";
                _installBtn.Text = "完成";
                _installBtn.Enabled = true;
                _cancelBtn.Visible = false;
            }
            catch (Exception ex)
            {
                _statusLbl.ForeColor = Color.FromArgb(220, 38, 38);
                _statusLbl.Text = "安装失败：" + ex.Message;
                _installBtn.Enabled = true;
                _browseBtn.Enabled = true;
                _dirBox.Enabled = true;
                _desktopChk.Enabled = true;
                _autostartChk.Enabled = true;
                MessageBox.Show("安装过程中出现错误：\n" + ex.Message, Program.AppName, MessageBoxButtons.OK, MessageBoxIcon.Error);
            }
        }
    }
}
