using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Net;
using System.Security.Cryptography;
using System.Text;
using System.Threading.Tasks;
using System.Windows.Forms;

// Try Obuntu — Native Windows 10/11 (x64) Launcher for Full Desktop VM (WHPX + QEMU) & WSL2
// Compiles cleanly with built-in .NET Framework 4.8 csc.exe (C# 5) into a tiny single .exe
// (and packages into an MSIX for Microsoft Store distribution) with zero runtime downloads.
namespace TryObuntu
{
    public class MainForm : Form
    {
        private const string IsoUrl = "https://assets.obuntu.dev/iso/latest/obuntu-26.04.1-amd64.iso";
        private const string SumsUrl = "https://assets.obuntu.dev/iso/latest/SHA256SUMS";
        private const string IsoFileName = "obuntu-26.04.1-amd64.iso";

        private const string WslDistroName = "Obuntu";
        private const string WslRootfsUrl = "https://releases.ubuntu.com/26.04/ubuntu-26.04.1-wsl-amd64.wsl";
        private const string WslSumsUrl = "https://releases.ubuntu.com/26.04/SHA256SUMS";
        private const string WslRootfsFile = "ubuntu-26.04.1-wsl-amd64.wsl";
        private const string WslProvisionUrl = "https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/install-obuntu-wsl.sh";

        private readonly string _dataDir;
        private readonly string _isoPath;
        private readonly string _diskPath;
        private readonly string _sharedDir;
        private readonly string _wslBaseDir;
        private readonly string _wslDistroDir;
        private readonly string _wslRootfsPath;

        private readonly Label _statusLabel;
        private readonly Label _detailLabel;
        private readonly ProgressBar _progress;
        private readonly Button _startBtn;
        private readonly Button _wslBtn;
        private readonly Button _resetBtn;
        private readonly Button _removeWslBtn;
        private readonly Button _folderBtn;
        private readonly ComboBox _ramBox;

        public MainForm()
        {
            ServicePointManager.SecurityProtocol = SecurityProtocolType.Tls12;

            string localApp = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            _dataDir = Path.Combine(localApp, "ObuntuVM");
            _isoPath = Path.Combine(_dataDir, IsoFileName);
            _diskPath = Path.Combine(_dataDir, "obuntu-disk.qcow2");
            _sharedDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "ObuntuShared");

            _wslBaseDir = Path.Combine(localApp, "ObuntuWSL");
            _wslDistroDir = Path.Combine(_wslBaseDir, "distro");
            _wslRootfsPath = Path.Combine(_wslBaseDir, WslRootfsFile);

            Directory.CreateDirectory(_dataDir);
            Directory.CreateDirectory(_sharedDir);
            Directory.CreateDirectory(_wslBaseDir);

            Text = "Try Obuntu — Ubuntu 26.04.1 LTS (VM & WSL2)";
            Size = new Size(660, 440);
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
                Location = new Point(32, 24)
            };
            Controls.Add(title);

            var sub = new Label
            {
                Text = "Boot the full Hyprland desktop in a hardware VM (WHPX) or install Obuntu natively in WSL2.",
                Font = new Font("Segoe UI", 9.5f),
                ForeColor = Color.FromArgb(156, 167, 161),
                AutoSize = true,
                Location = new Point(34, 68)
            };
            Controls.Add(sub);

            _statusLabel = new Label
            {
                Text = "Checking environment…",
                Font = new Font("Consolas", 9.5f, FontStyle.Bold),
                ForeColor = Color.FromArgb(200, 245, 96),
                Size = new Size(585, 34),
                Location = new Point(34, 108)
            };
            Controls.Add(_statusLabel);

            _detailLabel = new Label
            {
                Text = "VM Shared: " + _sharedDir + "  |  WSL2: official Ubuntu 26.04.1 + Obuntu CLI/AI/Security",
                Font = new Font("Segoe UI", 8.5f),
                ForeColor = Color.FromArgb(140, 150, 145),
                Size = new Size(585, 30),
                Location = new Point(34, 146)
            };
            Controls.Add(_detailLabel);

            _progress = new ProgressBar
            {
                Location = new Point(34, 184),
                Size = new Size(576, 18),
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
                Location = new Point(34, 222)
            };
            Controls.Add(ramLabel);

            _ramBox = new ComboBox
            {
                DropDownStyle = ComboBoxStyle.DropDownList,
                Location = new Point(122, 218),
                Width = 110,
                BackColor = Color.FromArgb(22, 27, 34),
                ForeColor = Color.White
            };
            _ramBox.Items.AddRange(new object[] { "4096 MB", "6144 MB", "8192 MB" });
            _ramBox.SelectedIndex = 0;
            Controls.Add(_ramBox);

            // Primary actions row: Desktop VM + WSL2
            _startBtn = MakeButton("Boot Desktop VM", new Point(34, 266), new Size(280, 44), Color.FromArgb(51, 84, 245));
            _startBtn.Click += async (s, e) => await StartVmFlowAsync();
            Controls.Add(_startBtn);

            _wslBtn = MakeButton("Install Obuntu in WSL2", new Point(330, 266), new Size(280, 44), Color.FromArgb(20, 118, 86));
            _wslBtn.Click += async (s, e) => await StartWslFlowAsync();
            Controls.Add(_wslBtn);

            // Secondary utilities row
            _resetBtn = MakeButton("Reset VM Disk", new Point(34, 326), new Size(182, 38), Color.FromArgb(30, 37, 47));
            _resetBtn.Click += (s, e) => ResetDisk();
            Controls.Add(_resetBtn);

            _removeWslBtn = MakeButton("Remove WSL Distro", new Point(231, 326), new Size(182, 38), Color.FromArgb(30, 37, 47));
            _removeWslBtn.Click += async (s, e) => await RemoveWslDistroAsync();
            Controls.Add(_removeWslBtn);

            _folderBtn = MakeButton("Shared Folder", new Point(428, 326), new Size(182, 38), Color.FromArgb(30, 37, 47));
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
                Font = new Font("Segoe UI", 9.5f, FontStyle.Bold),
                Cursor = Cursors.Hand
            };
            b.FlatAppearance.BorderColor = Color.FromArgb(60, 72, 88);
            b.FlatAppearance.BorderSize = 1;
            return b;
        }

        private void SetBusy(bool busy)
        {
            _startBtn.Enabled = !busy;
            _wslBtn.Enabled = !busy;
            _resetBtn.Enabled = !busy;
            _removeWslBtn.Enabled = !busy;
            if (!busy)
            {
                _progress.Visible = false;
                _progress.Style = ProgressBarStyle.Continuous;
            }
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

        private static string RunCapture(string fileName, string arguments, out int exitCode)
        {
            try
            {
                var psi = new ProcessStartInfo(fileName, arguments)
                {
                    UseShellExecute = false,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    CreateNoWindow = true
                };
                using (var p = Process.Start(psi))
                {
                    if (p == null) { exitCode = -1; return ""; }
                    string stdout = p.StandardOutput.ReadToEnd();
                    string stderr = p.StandardError.ReadToEnd();
                    p.WaitForExit(15000);
                    exitCode = p.ExitCode;
                    return (stdout + "\n" + stderr).Replace("\0", "");
                }
            }
            catch
            {
                exitCode = -1;
                return "";
            }
        }

        private static bool IsWslInstalled()
        {
            int code;
            RunCapture("wsl.exe", "--status", out code);
            return code == 0;
        }

        private static bool IsObuntuWslRegistered()
        {
            int code;
            string output = RunCapture("wsl.exe", "--list --quiet", out code);
            if (code != 0) return false;
            foreach (var raw in output.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries))
            {
                if (string.Equals(raw.Trim(), WslDistroName, StringComparison.OrdinalIgnoreCase))
                    return true;
            }
            return false;
        }

        private void RefreshState()
        {
            bool hasQemu = FindQemuDir() != null;
            bool hasIso = File.Exists(_isoPath);
            bool hasWslDistro = IsObuntuWslRegistered();

            if (!hasQemu)
                _startBtn.Text = "Install QEMU & Boot VM";
            else if (!hasIso)
                _startBtn.Text = "Download ISO & Boot VM";
            else
                _startBtn.Text = "Boot Desktop VM";

            _wslBtn.Text = hasWslDistro ? "Open Obuntu (WSL2)" : "Install Obuntu in WSL2";
            _removeWslBtn.Enabled = hasWslDistro;

            if (hasWslDistro && hasQemu && hasIso)
                _statusLabel.Text = "Ready — both Desktop VM (WHPX) and Obuntu WSL2 are installed.";
            else if (hasWslDistro)
                _statusLabel.Text = "Obuntu WSL2 ready. You can also boot the full graphical ISO VM.";
            else if (hasQemu && hasIso)
                _statusLabel.Text = "Desktop VM ready (QEMU + verified ISO). Or install native WSL2.";
            else
                _statusLabel.Text = "Choose Full Desktop VM (~1.8 GB ISO) or native WSL2 (~399 MB Ubuntu 26.04.1).";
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

        private async Task RemoveWslDistroAsync()
        {
            if (!IsObuntuWslRegistered()) return;
            var r = MessageBox.Show(
                "Unregister and delete the 'Obuntu' WSL2 distribution and its files?",
                "Remove Obuntu WSL2", MessageBoxButtons.YesNo, MessageBoxIcon.Warning);
            if (r != DialogResult.Yes) return;

            SetBusy(true);
            try
            {
                _statusLabel.Text = "Removing Obuntu WSL2 distro…";
                _progress.Style = ProgressBarStyle.Marquee;
                _progress.Visible = true;
                await Task.Run(() =>
                {
                    int code;
                    RunCapture("wsl.exe", "--unregister " + WslDistroName, out code);
                });
                _statusLabel.Text = "Obuntu WSL2 distro removed.";
            }
            catch (Exception ex)
            {
                _statusLabel.Text = "WSL removal error: " + ex.Message;
            }
            finally
            {
                SetBusy(false);
                RefreshState();
            }
        }

        private async Task StartWslFlowAsync()
        {
            SetBusy(true);
            try
            {
                if (IsObuntuWslRegistered())
                {
                    LaunchWslTerminal();
                    return;
                }

                if (!IsWslInstalled())
                {
                    var ans = MessageBox.Show(
                        "WSL2 is not enabled on this PC yet.\n\nInstall WSL2 now via 'wsl --install --no-distribution' (requires Admin prompt and usually one reboot)?",
                        "Enable WSL2", MessageBoxButtons.YesNo, MessageBoxIcon.Information);
                    if (ans != DialogResult.Yes) return;

                    _statusLabel.Text = "Installing WSL2 feature (accept Administrator UAC prompt)…";
                    _progress.Style = ProgressBarStyle.Marquee;
                    _progress.Visible = true;

                    await Task.Run(() =>
                    {
                        var psi = new ProcessStartInfo("wsl.exe", "--install --no-distribution")
                        {
                            UseShellExecute = true,
                            Verb = "runas"
                        };
                        var p = Process.Start(psi);
                        if (p != null) p.WaitForExit();
                    });

                    if (!IsWslInstalled())
                    {
                        MessageBox.Show(
                            "WSL2 has been enabled. Please reboot Windows once, then reopen Try Obuntu and click 'Install Obuntu in WSL2'.",
                            "Reboot Required", MessageBoxButtons.OK, MessageBoxIcon.Information);
                        _statusLabel.Text = "WSL2 enabled — reboot Windows once, then click Install Obuntu in WSL2.";
                        return;
                    }
                }

                if (!File.Exists(_wslRootfsPath))
                {
                    await DownloadAndVerifyFileAsync(
                        WslRootfsUrl, WslSumsUrl, WslRootfsFile, _wslRootfsPath, "Ubuntu 26.04.1 WSL2 rootfs");
                }

                Directory.CreateDirectory(_wslDistroDir);
                _statusLabel.Text = "Importing official Ubuntu 26.04.1 LTS into WSL2 as 'Obuntu'…";
                _progress.Style = ProgressBarStyle.Marquee;
                _progress.Visible = true;

                int importCode = 0;
                string importOut = "";
                await Task.Run(() =>
                {
                    importOut = RunCapture(
                        "wsl.exe",
                        "--import " + WslDistroName + " \"" + _wslDistroDir + "\" \"" + _wslRootfsPath + "\" --version 2",
                        out importCode);
                });

                if (importCode != 0)
                    throw new InvalidOperationException("wsl --import failed: " + importOut.Trim());

                _statusLabel.Text = "Provisioning Obuntu CLI, AI, LLM & Security tools inside WSL2…";
                string winUser = Environment.UserName ?? "obuntu";
                string safeUser = SanitizeLinuxUser(winUser);
                string provisionCmd =
                    "curl -fsSL " + WslProvisionUrl + " | bash -s -- " + safeUser;

                await Task.Run(() =>
                {
                    var psi = new ProcessStartInfo("wsl.exe", "-d " + WslDistroName + " -u root -- bash -c \"" + provisionCmd + "\"")
                    {
                        UseShellExecute = true
                    };
                    var p = Process.Start(psi);
                    if (p != null) p.WaitForExit();
                });

                // Restart distro so /etc/wsl.conf (systemd + default user) takes effect
                await Task.Run(() =>
                {
                    int tc;
                    RunCapture("wsl.exe", "--terminate " + WslDistroName, out tc);
                });

                LaunchWslTerminal();
            }
            catch (Exception ex)
            {
                _statusLabel.Text = "WSL2 error: " + ex.Message;
            }
            finally
            {
                SetBusy(false);
                RefreshState();
            }
        }

        private static string SanitizeLinuxUser(string raw)
        {
            var sb = new StringBuilder();
            foreach (char c in raw.ToLowerInvariant())
            {
                if ((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_' || c == '-')
                    sb.Append(c);
            }
            string s = sb.ToString();
            if (string.IsNullOrEmpty(s) || s[0] < 'a' || s[0] > 'z') return "obuntu";
            return s;
        }

        private void LaunchWslTerminal()
        {
            _statusLabel.Text = "Launching Obuntu in WSL2…";
            try
            {
                Process.Start(new ProcessStartInfo("wt.exe", "new-tab --title \"Obuntu 26.04.1 (WSL2)\" wsl.exe -d " + WslDistroName)
                {
                    UseShellExecute = true
                });
            }
            catch
            {
                Process.Start(new ProcessStartInfo("wsl.exe", "-d " + WslDistroName)
                {
                    UseShellExecute = true
                });
            }
        }

        private async Task StartVmFlowAsync()
        {
            SetBusy(true);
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
                        _statusLabel.Text = "Please install QEMU (https://qemu.weilnetz.de/w64/) and click Boot Desktop VM again.";
                        return;
                    }
                }

                if (!File.Exists(_isoPath))
                {
                    await DownloadAndVerifyFileAsync(
                        IsoUrl, SumsUrl, IsoFileName, _isoPath, "Obuntu 26.04.1 amd64 ISO");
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
                SetBusy(false);
                RefreshState();
            }
        }

        private async Task DownloadAndVerifyFileAsync(string url, string sumsUrl, string fileName, string destPath, string label)
        {
            string tmp = destPath + ".part";
            _progress.Style = ProgressBarStyle.Continuous;
            _progress.Value = 0;
            _progress.Visible = true;
            _statusLabel.Text = "Downloading " + label + "…";

            using (var wc = new WebClient())
            {
                wc.Headers.Add("User-Agent", "TryObuntu-Windows/1.1");
                wc.DownloadProgressChanged += (s, ev) =>
                {
                    if (ev.ProgressPercentage >= 0 && ev.ProgressPercentage <= 100)
                        _progress.Value = ev.ProgressPercentage;
                    double mb = ev.BytesReceived / (1024.0 * 1024.0);
                    double tot = ev.TotalBytesToReceive / (1024.0 * 1024.0);
                    _statusLabel.Text = tot > 0
                        ? string.Format("Downloading {0}… {1:F0} / {2:F0} MB ({3}%)", label, mb, tot, ev.ProgressPercentage)
                        : string.Format("Downloading {0}… {1:F0} MB", label, mb);
                };
                await wc.DownloadFileTaskAsync(new Uri(url), tmp);
            }

            _statusLabel.Text = "Verifying SHA-256 checksum for " + fileName + "…";
            _progress.Style = ProgressBarStyle.Marquee;
            string expected = null;
            try
            {
                using (var wc = new WebClient())
                {
                    wc.Headers.Add("User-Agent", "TryObuntu-Windows/1.1");
                    string sums = await wc.DownloadStringTaskAsync(sumsUrl);
                    foreach (var line in sums.Split('\n'))
                    {
                        if (line.Contains(fileName))
                        {
                            var parts = line.Trim().Split(new[] { ' ', '\t' }, StringSplitOptions.RemoveEmptyEntries);
                            if (parts.Length >= 1 && parts[0].Length == 64) expected = parts[0].ToLowerInvariant();
                            break;
                        }
                    }
                }
            }
            catch { }

            if (expected == null)
            {
                File.Delete(tmp);
                throw new InvalidOperationException("Could not fetch SHA256SUMS to verify the download. Try again later.");
            }
            {
                string actual = await Task.Run(() => ComputeSha256(tmp));
                if (!string.Equals(actual, expected, StringComparison.OrdinalIgnoreCase))
                {
                    File.Delete(tmp);
                    throw new InvalidOperationException("SHA-256 verification failed. Deleted corrupted download.");
                }
            }

            if (File.Exists(destPath)) File.Delete(destPath);
            File.Move(tmp, destPath);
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
