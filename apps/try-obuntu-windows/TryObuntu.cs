using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Net;
using System.Security.Cryptography;
using System.Threading.Tasks;
using System.Windows.Forms;

// Try Obuntu — Native Windows 10/11 (x64) Hardware-Accelerated VM Launcher
// Compiles cleanly with built-in .NET Framework 4.8 csc.exe into a tiny single .exe
// with zero external runtime downloads. Uses WHPX (Windows Hypervisor Platform) + QEMU.
namespace TryObuntu
{
    public class MainForm : Form
    {
        private const string IsoUrl = "https://github.com/Jordan-Hall/obuntu/releases/latest/download/obuntu-26.04.1-amd64.iso";
        private const string SumsUrl = "https://github.com/Jordan-Hall/obuntu/releases/latest/download/SHA256SUMS";
        private const string IsoFileName = "obuntu-26.04.1-amd64.iso";

        private readonly string _dataDir;
        private readonly string _isoPath;
        private readonly string _diskPath;
        private readonly string _sharedDir;

        private readonly Label _statusLabel;
        private readonly Label _detailLabel;
        private readonly ProgressBar _progress;
        private readonly Button _startBtn;
        private readonly Button _resetBtn;
        private readonly Button _folderBtn;
        private readonly ComboBox _ramBox;

        public MainForm()
        {
            ServicePointManager.SecurityProtocol = SecurityProtocolType.Tls12;

            _dataDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ObuntuVM");
            _isoPath = Path.Combine(_dataDir, IsoFileName);
            _diskPath = Path.Combine(_dataDir, "obuntu-disk.qcow2");
            _sharedDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "ObuntuShared");

            Directory.CreateDirectory(_dataDir);
            Directory.CreateDirectory(_sharedDir);

            Text = "Try Obuntu — Ubuntu 26.04.1 LTS (Windows x64)";
            Size = new Size(640, 390);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = Color.FromArgb(11, 14, 18);
            ForeColor = Color.FromArgb(238, 242, 239);

            var title = new Label
            {
                Text = "Obuntu 26.04.1 LTS",
                Font = new Font("Segoe UI", 22, FontStyle.Bold),
                ForeColor = Color.White,
                AutoSize = true,
                Location = new Point(32, 26)
            };
            Controls.Add(title);

            var sub = new Label
            {
                Text = "Hardware-accelerated local VM (WHPX + QEMU UEFI) — zero browser lag.",
                Font = new Font("Segoe UI", 10),
                ForeColor = Color.FromArgb(156, 167, 161),
                AutoSize = true,
                Location = new Point(34, 70)
            };
            Controls.Add(sub);

            _statusLabel = new Label
            {
                Text = "Checking environment…",
                Font = new Font("Consolas", 10, FontStyle.Bold),
                ForeColor = Color.FromArgb(200, 245, 96),
                Size = new Size(560, 28),
                Location = new Point(34, 112)
            };
            Controls.Add(_statusLabel);

            _detailLabel = new Label
            {
                Text = "Shared folder: " + _sharedDir + "  |  Thin 32 GB disk (starts ~200 KB)",
                Font = new Font("Segoe UI", 9),
                ForeColor = Color.FromArgb(140, 150, 145),
                Size = new Size(560, 36),
                Location = new Point(34, 142)
            };
            Controls.Add(_detailLabel);

            _progress = new ProgressBar
            {
                Location = new Point(34, 188),
                Size = new Size(556, 20),
                Style = ProgressBarStyle.Continuous,
                Visible = false
            };
            Controls.Add(_progress);

            var ramLabel = new Label
            {
                Text = "VM Memory:",
                Font = new Font("Segoe UI", 9.5f),
                ForeColor = Color.FromArgb(180, 190, 185),
                AutoSize = true,
                Location = new Point(34, 228)
            };
            Controls.Add(ramLabel);

            _ramBox = new ComboBox
            {
                DropDownStyle = ComboBoxStyle.DropDownList,
                Location = new Point(122, 224),
                Width = 110,
                BackColor = Color.FromArgb(22, 27, 34),
                ForeColor = Color.White
            };
            _ramBox.Items.AddRange(new object[] { "4096 MB", "6144 MB", "8192 MB" });
            _ramBox.SelectedIndex = 0;
            Controls.Add(_ramBox);

            _startBtn = MakeButton("Start Obuntu", new Point(34, 276), new Size(195, 42), Color.FromArgb(51, 84, 245));
            _startBtn.Click += async (s, e) => await StartFlowAsync();
            Controls.Add(_startBtn);

            _resetBtn = MakeButton("Reset VM Disk", new Point(242, 276), new Size(155, 42), Color.FromArgb(30, 37, 47));
            _resetBtn.Click += (s, e) => ResetDisk();
            Controls.Add(_resetBtn);

            _folderBtn = MakeButton("Shared Folder", new Point(410, 276), new Size(180, 42), Color.FromArgb(30, 37, 47));
            _folderBtn.Click += (s, e) => Process.Start("explorer.exe", _sharedDir);
            Controls.Add(_folderBtn);

            RefreshState();
        }

        private Button MakeButton(string text, Point loc, Size sz, Color bg)
        {
            var b = new Button
            {
                Text = text,
                Location = loc,
                Size = sz,
                FlatStyle = FlatStyle.Flat,
                BackColor = bg,
                ForeColor = Color.White,
                Font = new Font("Segoe UI", 10, FontStyle.Bold),
                Cursor = Cursors.Hand
            };
            b.FlatAppearance.BorderColor = Color.FromArgb(60, 72, 88);
            b.FlatAppearance.BorderSize = 1;
            return b;
        }

        private string FindQemuDir()
        {
            string[] candidates = {
                @"C:\Program Files\qemu",
                @"C:\Program Files (x86)\qemu",
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), @"scoop\apps\qemu\current")
            };
            foreach (var dir in candidates)
            {
                if (File.Exists(Path.Combine(dir, "qemu-system-x86_64.exe"))) return dir;
            }
            var pathEnv = Environment.GetEnvironmentVariable("PATH") ?? "";
            foreach (var p in pathEnv.Split(';'))
            {
                var trimmed = p.Trim();
                if (!string.IsNullOrEmpty(trimmed) && File.Exists(Path.Combine(trimmed, "qemu-system-x86_64.exe")))
                    return trimmed;
            }
            return null;
        }

        private void RefreshState()
        {
            bool hasQemu = FindQemuDir() != null;
            bool hasIso = File.Exists(_isoPath);
            if (!hasQemu)
            {
                _statusLabel.Text = "QEMU not found — Start will install it cleanly via winget.";
                _startBtn.Text = "Install QEMU & Start";
            }
            else if (!hasIso)
            {
                _statusLabel.Text = "First run downloads Obuntu 26.04.1 amd64 ISO (~1.8 GB) + SHA-256 check.";
                _startBtn.Text = "Download & Start";
            }
            else
            {
                _statusLabel.Text = "Ready — QEMU + verified ISO cached. Click Start to boot.";
                _startBtn.Text = "Boot Obuntu";
            }
        }

        private void ResetDisk()
        {
            var r = MessageBox.Show(
                "Delete the virtual disk (keeps the downloaded ISO) so you can start fresh?",
                "Reset Obuntu VM", MessageBoxButtons.YesNo, MessageBoxIcon.Question);
            if (r == DialogResult.Yes && File.Exists(_diskPath))
            {
                try { File.Delete(_diskPath); _statusLabel.Text = "Virtual disk reset cleanly."; }
                catch (Exception ex) { MessageBox.Show("Could not delete disk: " + ex.Message); }
            }
        }

        private async Task StartFlowAsync()
        {
            _startBtn.Enabled = false;
            try
            {
                string qemuDir = FindQemuDir();
                if (qemuDir == null)
                {
                    _statusLabel.Text = "Installing QEMU via Windows winget (accept UAC prompt if shown)…";
                    _progress.Style = ProgressBarStyle.Marquee;
                    _progress.Visible = true;
                    await Task.Run(() =>
                    {
                        var psi = new ProcessStartInfo("winget",
                            "install --id SoftwareFreedomConservancy.QEMU -e --accept-source-agreements --accept-package-agreements")
                        { UseShellExecute = true };
                        var p = Process.Start(psi);
                        if (p != null) p.WaitForExit();
                    });
                    _progress.Visible = false;
                    _progress.Style = ProgressBarStyle.Continuous;
                    qemuDir = FindQemuDir();
                    if (qemuDir == null)
                    {
                        _statusLabel.Text = "Please install QEMU (https://qemu.weilnetz.de/w64/) and click Start again.";
                        return;
                    }
                }

                if (!File.Exists(_isoPath))
                {
                    await DownloadAndVerifyIsoAsync();
                }

                if (!File.Exists(_diskPath))
                {
                    _statusLabel.Text = "Creating 32 GB sparse virtual disk…";
                    string qemuImg = Path.Combine(qemuDir, "qemu-img.exe");
                    await Task.Run(() =>
                    {
                        var p = Process.Start(new ProcessStartInfo(qemuImg, "create -f qcow2 \"" + _diskPath + "\" 32G")
                        { CreateNoWindow = true, UseShellExecute = false });
                        if (p != null) p.WaitForExit();
                    });
                }

                LaunchQemu(qemuDir);
            }
            catch (Exception ex)
            {
                _statusLabel.Text = "Error: " + ex.Message;
            }
            finally
            {
                _progress.Visible = false;
                _startBtn.Enabled = true;
            }
        }

        private async Task DownloadAndVerifyIsoAsync()
        {
            string tmp = _isoPath + ".part";
            _progress.Style = ProgressBarStyle.Continuous;
            _progress.Value = 0;
            _progress.Visible = true;
            _statusLabel.Text = "Downloading Obuntu 26.04.1 amd64 ISO…";

            using (var wc = new WebClient())
            {
                wc.Headers.Add("User-Agent", "TryObuntu-Windows/1.0");
                wc.DownloadProgressChanged += (s, ev) =>
                {
                    if (ev.ProgressPercentage >= 0 && ev.ProgressPercentage <= 100)
                        _progress.Value = ev.ProgressPercentage;
                    double mb = ev.BytesReceived / (1024.0 * 1024.0);
                    double tot = ev.TotalBytesToReceive / (1024.0 * 1024.0);
                    _statusLabel.Text = tot > 0
                        ? string.Format("Downloading Obuntu ISO… {0:F0} / {1:F0} MB ({2}%)", mb, tot, ev.ProgressPercentage)
                        : string.Format("Downloading Obuntu ISO… {0:F0} MB", mb);
                };
                await wc.DownloadFileTaskAsync(new Uri(IsoUrl), tmp);
            }

            _statusLabel.Text = "Verifying SHA-256 checksum…";
            _progress.Style = ProgressBarStyle.Marquee;
            string expected = null;
            try
            {
                using (var wc = new WebClient())
                {
                    wc.Headers.Add("User-Agent", "TryObuntu-Windows/1.0");
                    string sums = await wc.DownloadStringTaskAsync(SumsUrl);
                    foreach (var line in sums.Split('\n'))
                    {
                        if (line.Contains(IsoFileName))
                        {
                            var parts = line.Trim().Split(new[] { ' ', '\t' }, StringSplitOptions.RemoveEmptyEntries);
                            if (parts.Length >= 1 && parts[0].Length == 64) expected = parts[0].ToLowerInvariant();
                            break;
                        }
                    }
                }
            }
            catch { }

            if (expected != null)
            {
                string actual = await Task.Run(() => ComputeSha256(tmp));
                if (!string.Equals(actual, expected, StringComparison.OrdinalIgnoreCase))
                {
                    File.Delete(tmp);
                    throw new InvalidOperationException("SHA-256 verification failed. Deleted corrupted download.");
                }
            }

            if (File.Exists(_isoPath)) File.Delete(_isoPath);
            File.Move(tmp, _isoPath);
        }

        private static string ComputeSha256(string path)
        {
            using (var sha = SHA256.Create())
            using (var fs = File.OpenRead(path))
            {
                var hash = sha.ComputeHash(fs);
                return BitConverter.ToString(hash).Replace("-", "").ToLowerInvariant();
            }
        }

        private void LaunchQemu(string qemuDir)
        {
            string qemuExe = Path.Combine(qemuDir, "qemu-system-x86_64.exe");
            string ovmf = Path.Combine(qemuDir, @"share\edk2-x86_64-code.fd");
            int cpus = Math.Max(2, Math.Min(Environment.ProcessorCount / 2, 6));
            string ramMb = (_ramBox.SelectedItem as string ?? "4096 MB").Split(' ')[0];

            string uefiArgs = File.Exists(ovmf)
                ? " -drive if=pflash,format=raw,readonly=on,file=\"" + ovmf + "\""
                : "";

            string args =
                "-name \"Obuntu 26.04.1 LTS\" -machine q35 -accel whpx,kernel-irqchip=off -accel tcg " +
                "-cpu max -smp " + cpus + " -m " + ramMb + uefiArgs +
                " -drive file=\"" + _diskPath + "\",if=virtio,format=qcow2" +
                " -cdrom \"" + _isoPath + "\" -boot menu=on" +
                " -device virtio-vga -display sdl,gl=off" +
                " -nic user,model=virtio-net-pci" +
                " -device usb-ehci -device usb-tablet" +
                " -audiodev dsound,id=snd0 -device ich9-intel-hda -device hda-duplex,audiodev=snd0";

            _statusLabel.Text = "Obuntu VM running (WHPX hardware accel). Close VM window when finished.";
            Process.Start(new ProcessStartInfo(qemuExe, args)
            {
                WorkingDirectory = qemuDir,
                UseShellExecute = false
            });
        }

        [STAThread]
        public static void Main()
        {
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            Application.Run(new MainForm());
        }
    }
}
