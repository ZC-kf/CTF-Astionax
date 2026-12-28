using System.Diagnostics;
using System.IO.Compression;
using System.Reflection;
using System.Text;

namespace CTFAstionaxSetup;

internal static class Program
{
    internal const string ProductName = "CTF-Astionax中枢";
    internal const string Version = "2026.12.28.2";

    [STAThread]
    private static int Main(string[] args)
    {
        string target = DefaultTarget();
        bool silent = false;
        bool noShortcuts = false;
        bool launch = false;

        for (int i = 0; i < args.Length; i++)
        {
            switch (args[i])
            {
                case "--target":
                case "-t":
                    if (i + 1 < args.Length) target = args[++i];
                    break;
                case "--silent":
                    silent = true;
                    break;
                case "--no-shortcuts":
                    noShortcuts = true;
                    break;
                case "--launch":
                    launch = true;
                    break;
                case "--version":
                    return 0;
            }
        }

        if (silent)
        {
            try
            {
                Installer.Install(target, !noShortcuts, !noShortcuts, launch, null);
                return 0;
            }
            catch (Exception ex)
            {
                try
                {
                    string log = Path.Combine(Path.GetTempPath(), "CTF-Astionax-setup-error.log");
                    File.WriteAllText(log, ex.ToString(), new UTF8Encoding(false));
                }
                catch
                {
                    // 安装失败时返回非零退出码；静默模式不弹窗。
                }
                return 1;
            }
        }

        Application.SetHighDpiMode(HighDpiMode.PerMonitorV2);
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        Application.Run(new SetupForm(target));
        return 0;
    }

    internal static string DefaultTarget()
    {
        return Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "Programs",
            ProductName);
    }
}

internal static class Installer
{
    internal static string Install(
        string target,
        bool createDesktopShortcut,
        bool createStartMenuShortcut,
        bool launchAfter,
        Action<string, int>? progress)
    {
        if (string.IsNullOrWhiteSpace(target))
            throw new InvalidOperationException("安装位置不能为空。");

        target = Path.GetFullPath(target.Trim().Trim('"'));
        string rootPrefix = target.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)
                            + Path.DirectorySeparatorChar;
        string appDir = Path.Combine(target, "02-Control", "app");
        Directory.CreateDirectory(appDir);

        using Stream? payload = Assembly.GetExecutingAssembly().GetManifestResourceStream("payload.zip");
        if (payload is null)
            throw new InvalidOperationException("安装器缺少内置载荷，请使用完整安装包重试。");

        using ZipArchive archive = new(payload, ZipArchiveMode.Read, leaveOpen: false);
        int total = archive.Entries.Count(e => !string.IsNullOrEmpty(e.Name));
        int done = 0;
        foreach (ZipArchiveEntry entry in archive.Entries)
        {
            if (string.IsNullOrEmpty(entry.Name))
                continue;

            string rel = entry.FullName.Replace('\\', '/').TrimStart('/');
            if (rel.Length == 0 || rel.Contains("..", StringComparison.Ordinal) || Path.IsPathRooted(rel))
                throw new InvalidOperationException("安装载荷包含非法路径：" + rel);

            string dest = Path.GetFullPath(Path.Combine(target, rel.Replace('/', Path.DirectorySeparatorChar)));
            if (!dest.StartsWith(rootPrefix, StringComparison.OrdinalIgnoreCase))
                throw new InvalidOperationException("安装载荷路径越界：" + rel);

            string? parent = Path.GetDirectoryName(dest);
            if (!string.IsNullOrEmpty(parent))
                Directory.CreateDirectory(parent);
            entry.ExtractToFile(dest, overwrite: true);
            done++;
            progress?.Invoke("正在安装：" + Path.GetFileName(dest), total == 0 ? 80 : (int)(80.0 * done / total));
        }

        string exePath = Path.Combine(appDir, "ccb-desktop.exe");
        if (!File.Exists(exePath))
            throw new InvalidOperationException("安装完成后未找到程序入口 ccb-desktop.exe。");

        if (createDesktopShortcut)
        {
            string desktop = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);
            CreateShortcut(Path.Combine(desktop, Program.ProductName + ".lnk"), exePath, appDir);
        }
        if (createStartMenuShortcut)
        {
            string programs = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.StartMenu),
                "Programs",
                Program.ProductName);
            Directory.CreateDirectory(programs);
            CreateShortcut(Path.Combine(programs, Program.ProductName + ".lnk"), exePath, appDir);
        }

        progress?.Invoke("安装完成", 100);
        if (launchAfter)
            Launch(exePath);
        return exePath;
    }

    internal static void Launch(string exePath)
    {
        if (!File.Exists(exePath))
            return;
        Process.Start(new ProcessStartInfo(exePath)
        {
            UseShellExecute = true,
            WorkingDirectory = Path.GetDirectoryName(exePath) ?? Environment.CurrentDirectory,
        });
    }

    private static void CreateShortcut(string linkPath, string targetPath, string workingDir)
    {
        try
        {
            string? parent = Path.GetDirectoryName(linkPath);
            if (!string.IsNullOrEmpty(parent))
                Directory.CreateDirectory(parent);

            string script =
                "$shell = New-Object -ComObject WScript.Shell; " +
                "$s = $shell.CreateShortcut(" + PsQuote(linkPath) + "); " +
                "$s.TargetPath = " + PsQuote(targetPath) + "; " +
                "$s.WorkingDirectory = " + PsQuote(workingDir) + "; " +
                "$s.IconLocation = " + PsQuote(targetPath + ",0") + "; " +
                "$s.Description = " + PsQuote(Program.ProductName + " · 本地 CTF 比赛档案、协作与解题工作台") + "; " +
                "$s.Save()";
            string encoded = Convert.ToBase64String(Encoding.Unicode.GetBytes(script));
            using Process? p = Process.Start(new ProcessStartInfo("powershell.exe")
            {
                Arguments = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -EncodedCommand " + encoded,
                UseShellExecute = false,
                CreateNoWindow = true,
                WindowStyle = ProcessWindowStyle.Hidden,
            });
            p?.WaitForExit(10_000);
        }
        catch
        {
            // 快捷方式失败不回滚已安装的程序；用户可直接运行 02-Control\\app\\ccb-desktop.exe。
        }
    }

    private static string PsQuote(string value)
    {
        return "'" + value.Replace("'", "''") + "'";
    }
}

internal sealed class SetupForm : Form
{
    private readonly TextBox _path = new();
    private readonly CheckBox _desktop = new();
    private readonly CheckBox _launch = new();
    private readonly Label _status = new();
    private readonly ProgressBar _bar = new();
    private readonly Button _install = new();
    private readonly Button _cancel = new();
    private readonly Button _browse = new();
    private bool _busy;

    private static Color Bg => Color.FromArgb(11, 11, 13);
    private static Color PanelBg => Color.FromArgb(21, 21, 26);
    private static Color Accent => Color.FromArgb(154, 114, 245);
    private static Color Muted => Color.FromArgb(154, 154, 166);

    internal SetupForm(string initialTarget)
    {
        Text = Program.ProductName + " 安装程序";
        ClientSize = new Size(680, 500);
        StartPosition = FormStartPosition.CenterScreen;
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        MinimizeBox = false;
        BackColor = Bg;
        ForeColor = Color.FromArgb(240, 240, 245);
        Font = new Font("Microsoft YaHei UI", 9.5f);
        AutoScaleMode = AutoScaleMode.Dpi;

        PictureBox logo = new()
        {
            Location = new Point(26, 20),
            Size = new Size(100, 56),
            SizeMode = PictureBoxSizeMode.Zoom,
            BackColor = Color.Transparent,
        };
        try
        {
            using Stream? art = Assembly.GetExecutingAssembly().GetManifestResourceStream("ax-brand.png");
            if (art is not null)
                logo.Image = Image.FromStream(art);
        }
        catch
        {
            // 标志加载失败不影响安装。
        }
        Controls.Add(logo);

        Label title = new()
        {
            Text = Program.ProductName,
            Location = new Point(138, 16),
            AutoSize = true,
            Font = new Font("Microsoft YaHei UI", 18f, FontStyle.Bold),
            ForeColor = Color.White,
            BackColor = Color.Transparent,
        };
        Controls.Add(title);

        Label subtitle = new()
        {
            Text = "安装程序 v" + Program.Version + "  ·  Astrionax 星冽（AX）",
            Location = new Point(140, 50),
            AutoSize = true,
            Font = new Font("Microsoft YaHei UI", 9f),
            ForeColor = Muted,
            BackColor = Color.Transparent,
        };
        Controls.Add(subtitle);

        Controls.Add(new Panel
        {
            Location = new Point(0, 92),
            Size = new Size(680, 1),
            BackColor = Color.FromArgb(40, 40, 47),
        });

        Panel warn = new()
        {
            Location = new Point(26, 108),
            Size = new Size(628, 62),
            BackColor = Color.FromArgb(25, 21, 17),
        };
        warn.Controls.Add(new Panel
        {
            Location = new Point(0, 0),
            Size = new Size(3, 62),
            BackColor = Color.FromArgb(245, 165, 36),
        });
        warn.Controls.Add(new Label
        {
            Text = "注意：本软件仅用于 CTF 竞赛解题学习，其他用途后果自负；请遵守当地法律法规。\r\n安装即表示你已阅读并同意程序内的《免责声明与使用须知》。",
            Location = new Point(16, 10),
            Size = new Size(600, 44),
            ForeColor = Color.FromArgb(255, 213, 138),
            BackColor = Color.Transparent,
            Font = new Font("Microsoft YaHei UI", 9f),
        });
        Controls.Add(warn);

        Label pathLabel = new()
        {
            Text = "安装位置",
            Location = new Point(26, 186),
            AutoSize = true,
            ForeColor = Color.FromArgb(182, 182, 192),
            BackColor = Color.Transparent,
            Font = new Font("Microsoft YaHei UI", 9f),
        };
        Controls.Add(pathLabel);

        _path.Location = new Point(26, 210);
        _path.Size = new Size(520, 32);
        _path.Text = initialTarget;
        _path.BackColor = PanelBg;
        _path.ForeColor = Color.FromArgb(240, 240, 245);
        _path.BorderStyle = BorderStyle.FixedSingle;
        _path.Font = new Font("Microsoft YaHei UI", 10f);
        Controls.Add(_path);

        _browse.Text = "浏览…";
        _browse.Location = new Point(554, 209);
        _browse.Size = new Size(100, 34);
        StyleSecondaryButton(_browse);
        _browse.Click += (_, _) => BrowseFolder();
        Controls.Add(_browse);

        _desktop.Text = "创建桌面快捷方式";
        _desktop.Location = new Point(26, 258);
        _desktop.AutoSize = true;
        _desktop.Checked = true;
        _desktop.BackColor = Color.Transparent;
        _desktop.ForeColor = Color.FromArgb(216, 216, 224);
        Controls.Add(_desktop);

        _launch.Text = "安装完成后启动程序";
        _launch.Location = new Point(26, 288);
        _launch.AutoSize = true;
        _launch.Checked = true;
        _launch.BackColor = Color.Transparent;
        _launch.ForeColor = Color.FromArgb(216, 216, 224);
        Controls.Add(_launch);

        Label info = new()
        {
            Text = "程序安装到 02-Control\\app；升级时只覆盖程序文件，不会删除工作区、设置、录像、日志等用户数据。",
            Location = new Point(26, 322),
            Size = new Size(628, 24),
            ForeColor = Color.FromArgb(126, 126, 139),
            BackColor = Color.Transparent,
            Font = new Font("Microsoft YaHei UI", 8.5f),
        };
        Controls.Add(info);

        _status.Text = "等待安装";
        _status.Location = new Point(26, 360);
        _status.Size = new Size(628, 22);
        _status.ForeColor = Color.FromArgb(182, 182, 192);
        _status.BackColor = Color.Transparent;
        _status.Font = new Font("Microsoft YaHei UI", 9f);
        Controls.Add(_status);

        _bar.Location = new Point(26, 390);
        _bar.Size = new Size(628, 10);
        _bar.Minimum = 0;
        _bar.Maximum = 100;
        _bar.Style = ProgressBarStyle.Continuous;
        Controls.Add(_bar);

        _install.Text = "立即安装";
        _install.Location = new Point(466, 420);
        _install.Size = new Size(188, 44);
        StylePrimaryButton(_install);
        _install.Click += (_, _) => StartInstall();
        Controls.Add(_install);

        _cancel.Text = "退出";
        _cancel.Location = new Point(366, 420);
        _cancel.Size = new Size(86, 44);
        StyleSecondaryButton(_cancel);
        _cancel.Click += (_, _) => { if (!_busy) Close(); };
        Controls.Add(_cancel);

        Label footer = new()
        {
            Text = "作者：凛枫 (Linfeng) · Astrionax 星冽（AX）  |  仅用于 CTF 解题学习",
            Location = new Point(0, 472),
            Size = new Size(680, 20),
            TextAlign = ContentAlignment.MiddleCenter,
            ForeColor = Color.FromArgb(111, 111, 122),
            BackColor = Color.Transparent,
            Font = new Font("Microsoft YaHei UI", 8.5f),
        };
        Controls.Add(footer);

        FormClosing += (_, e) => { if (_busy) e.Cancel = true; };
    }

    private static void StylePrimaryButton(Button b)
    {
        b.FlatStyle = FlatStyle.Flat;
        b.FlatAppearance.BorderSize = 0;
        b.BackColor = Accent;
        b.ForeColor = Color.FromArgb(10, 7, 20);
        b.Font = new Font("Microsoft YaHei UI", 10f, FontStyle.Bold);
        b.Cursor = Cursors.Hand;
        b.MouseEnter += (_, _) => { if (b.Enabled) b.BackColor = Color.FromArgb(180, 148, 255); };
        b.MouseLeave += (_, _) => { if (b.Enabled) b.BackColor = Accent; };
    }

    private static void StyleSecondaryButton(Button b)
    {
        b.FlatStyle = FlatStyle.Flat;
        b.FlatAppearance.BorderSize = 1;
        b.FlatAppearance.BorderColor = Color.FromArgb(58, 58, 68);
        b.BackColor = Color.FromArgb(27, 27, 33);
        b.ForeColor = Color.FromArgb(230, 230, 236);
        b.Font = new Font("Microsoft YaHei UI", 9f);
        b.Cursor = Cursors.Hand;
    }

    private void BrowseFolder()
    {
        if (_busy)
            return;
        using FolderBrowserDialog dialog = new()
        {
            Description = "选择 CTF-Astionax中枢 的安装位置",
            UseDescriptionForTitle = true,
            SelectedPath = Directory.Exists(_path.Text) ? _path.Text : Program.DefaultTarget(),
            ShowNewFolderButton = true,
        };
        string? parent = Path.GetDirectoryName(_path.Text);
        if (!Directory.Exists(dialog.SelectedPath) && !string.IsNullOrEmpty(parent) && Directory.Exists(parent))
            dialog.SelectedPath = parent;
        if (dialog.ShowDialog(this) == DialogResult.OK)
            _path.Text = dialog.SelectedPath;
    }

    private void SetBusy(bool busy)
    {
        _busy = busy;
        _path.Enabled = !busy;
        _browse.Enabled = !busy;
        _desktop.Enabled = !busy;
        _launch.Enabled = !busy;
        _install.Enabled = !busy;
        _cancel.Enabled = !busy;
        UseWaitCursor = busy;
    }

    private void StartInstall()
    {
        if (_busy)
            return;
        string target = _path.Text.Trim().Trim('"');
        if (target.Length == 0)
        {
            MessageBox.Show(this, "请选择安装位置。", Program.ProductName, MessageBoxButtons.OK, MessageBoxIcon.Warning);
            return;
        }
        try
        {
            target = Path.GetFullPath(target);
        }
        catch (Exception ex)
        {
            MessageBox.Show(this, "安装位置无效：" + ex.Message, Program.ProductName, MessageBoxButtons.OK, MessageBoxIcon.Warning);
            return;
        }
        string marker = Path.Combine(target, "02-Control", "app", "ccb-desktop.exe");
        if (Directory.Exists(target) && !File.Exists(marker) && Directory.GetFileSystemEntries(target).Length > 0)
        {
            DialogResult answer = MessageBox.Show(
                this,
                "目标目录非空，且不是 CTF-Astionax中枢 的安装目录。\r\n仍要安装到这个目录吗？（只会新增/覆盖本程序文件）",
                Program.ProductName,
                MessageBoxButtons.YesNo,
                MessageBoxIcon.Question);
            if (answer != DialogResult.Yes)
                return;
        }

        SetBusy(true);
        _bar.Value = 0;
        _status.Text = "正在准备安装…";
        Application.DoEvents();
        try
        {
            Installer.Install(target, _desktop.Checked, true, false, (message, percent) =>
            {
                _status.Text = message;
                _bar.Value = Math.Clamp(percent, 0, 100);
                Application.DoEvents();
            });
            _status.Text = "安装完成";
            _bar.Value = 100;
            SetBusy(false);
            MessageBox.Show(
                this,
                Program.ProductName + " 已安装到：\r\n" + target + "\r\n\r\n桌面与开始菜单快捷方式已创建。\r\n首次启动时需要阅读并确认免责声明。",
                "安装完成",
                MessageBoxButtons.OK,
                MessageBoxIcon.Information);
            if (_launch.Checked)
                Installer.Launch(Path.Combine(target, "02-Control", "app", "ccb-desktop.exe"));
            Close();
        }
        catch (Exception ex)
        {
            SetBusy(false);
            _bar.Value = 0;
            _status.Text = "安装失败";
            MessageBox.Show(
                this,
                "安装失败：\r\n" + ex.Message + "\r\n\r\n请确认程序未被运行，并检查安装目录权限后重试。",
                "安装失败",
                MessageBoxButtons.OK,
                MessageBoxIcon.Error);
        }
    }
}
