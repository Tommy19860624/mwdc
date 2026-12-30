using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using Microsoft.Win32;

[assembly: AssemblyTitle("MWDC Setup")]
[assembly: AssemblyProduct("MWDC")]
[assembly: AssemblyCompany("MWDC")]
[assembly: AssemblyInformationalVersion("VERSION")]
[assembly: AssemblyVersion("VERSION.0")]
[assembly: AssemblyFileVersion("VERSION.0")]

internal static class Setup
{
    const string Name = "MWDC";
    const string Version = "VERSION";
    const string Key = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\MWDC";
    static readonly string Local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
    static readonly string Menu = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "MWDC.lnk");
    static readonly string Desktop = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "MWDC.lnk");
    static readonly string DefaultDir = Path.Combine(Local, "Programs", Name);
    static readonly string Source = Assembly.GetExecutingAssembly().Location;

    [STAThread]
    static int Main(string[] args)
    {
        bool quiet = Array.IndexOf(args, "/S") >= 0;
        bool remove = Array.IndexOf(args, "/U") >= 0;
        try
        {
            Application.EnableVisualStyles();
            string dir = DefaultDir;
            using (var key = Registry.CurrentUser.OpenSubKey(Key))
            {
                if (key != null) dir = key.GetValue("InstallLocation", DefaultDir).ToString();
                if (remove && key == null) return 0;
            }
            if (remove)
            {
                if (!quiet && MessageBox.Show("卸载 MWDC？本地配置和索引会保留。", Name,
                    MessageBoxButtons.YesNo, MessageBoxIcon.Question) != DialogResult.Yes) return 0;
                Uninstall(dir);
                return 0;
            }
            bool desktop = true, launch = false;
            if (!quiet)
            {
                using (var form = new Form { Text = "安装 MWDC " + Version, Width = 500, Height = 245,
                    StartPosition = FormStartPosition.CenterScreen, FormBorderStyle = FormBorderStyle.FixedDialog,
                    MaximizeBox = false, MinimizeBox = false, AutoScaleMode = AutoScaleMode.Dpi })
                {
                    var path = new TextBox { Left = 16, Top = 42, Width = 350, Text = dir };
                    var browse = new Button { Left = 376, Top = 40, Width = 85, Text = "浏览…" };
                    browse.Click += delegate {
                        using (var picker = new FolderBrowserDialog { SelectedPath = path.Text })
                            if (picker.ShowDialog(form) == DialogResult.OK)
                                path.Text = Path.GetFileName(picker.SelectedPath) == Name
                                    ? picker.SelectedPath : Path.Combine(picker.SelectedPath, Name);
                    };
                    var shortcut = new CheckBox { Left = 16, Top = 78, AutoSize = true, Checked = true, Text = "创建桌面快捷方式" };
                    var start = new CheckBox { Left = 16, Top = 106, AutoSize = true, Checked = true, Text = "安装完成后启动 MWDC" };
                    var install = new Button { Left = 270, Top = 148, Width = 90, Text = "安装", DialogResult = DialogResult.OK };
                    var cancel = new Button { Left = 371, Top = 148, Width = 90, Text = "取消", DialogResult = DialogResult.Cancel };
                    form.Controls.AddRange(new Control[] { new Label { Left = 16, Top = 15, AutoSize = true, Text = "安装位置" },
                        path, browse, shortcut, start, install, cancel });
                    form.AcceptButton = install;
                    form.CancelButton = cancel;
                    if (form.ShowDialog() != DialogResult.OK) return 0;
                    dir = Path.GetFullPath(path.Text.Trim());
                    desktop = shortcut.Checked;
                    launch = start.Checked;
                }
            }
            Install(dir, desktop);
            if (launch) Process.Start(Path.Combine(dir, "MWDC.exe"));
            else if (!quiet) MessageBox.Show("MWDC " + Version + " 已安装。", Name);
            return 0;
        }
        catch (Exception ex)
        {
            if (!quiet) MessageBox.Show(ex.Message, Name, MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
    }

    static void Install(string dir, bool desktop)
    {
        string exe = Path.Combine(dir, "MWDC.exe");
        string setup = Path.Combine(dir, "Uninstall.exe");
        if (File.Exists(exe) && !File.Exists(setup))
            throw new IOException("此目录已有 MWDC.exe，请选择新的安装目录。");
        Directory.CreateDirectory(dir);
        string staged = Path.Combine(dir, Path.GetRandomFileName());
        try
        {
            using (var payload = Assembly.GetExecutingAssembly().GetManifestResourceStream("mwdc_payload.exe"))
            using (var file = new FileStream(staged, FileMode.CreateNew, FileAccess.Write))
                payload.CopyTo(file);
            if (File.Exists(exe)) File.Replace(staged, exe, null);
            else File.Move(staged, exe);
        }
        finally { File.Delete(staged); }
        if (!String.Equals(Source, setup, StringComparison.OrdinalIgnoreCase)) File.Copy(Source, setup, true);
        Shortcut(Menu, exe);
        if (desktop) Shortcut(Desktop, exe);
        using (var key = Registry.CurrentUser.CreateSubKey(Key))
        {
            key.SetValue("DisplayName", Name);
            key.SetValue("Publisher", Name);
            key.SetValue("DisplayVersion", Version);
            key.SetValue("InstallLocation", dir);
            key.SetValue("DisplayIcon", exe);
            key.SetValue("UninstallString", "\"" + setup + "\" /U");
            key.SetValue("QuietUninstallString", "\"" + setup + "\" /U /S");
            key.SetValue("EstimatedSize", (int)((new FileInfo(exe).Length + new FileInfo(setup).Length) / 1024));
            key.SetValue("NoModify", 1);
            key.SetValue("NoRepair", 1);
        }
    }

    static void Shortcut(string path, string exe)
    {
        dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
        dynamic link = shell.CreateShortcut(path);
        link.TargetPath = exe;
        link.WorkingDirectory = Path.GetDirectoryName(exe);
        link.Save();
    }

    static void Uninstall(string dir)
    {
        string exe = Path.Combine(dir, "MWDC.exe");
        string setup = Path.Combine(dir, "Uninstall.exe");
        File.Delete(exe);
        File.Delete(Menu);
        File.Delete(Desktop);
        Registry.CurrentUser.DeleteSubKeyTree(Key, false);
        if (String.Equals(Source, setup, StringComparison.OrdinalIgnoreCase))
            MoveFileEx(setup, null, 4);
        else File.Delete(setup);
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    static extern bool MoveFileEx(string path, string destination, int flags);
}