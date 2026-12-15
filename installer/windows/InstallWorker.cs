using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using Microsoft.Win32;

internal sealed class InstallWorker
{
    private const string SetupFormat = "Rustriva per-user setup v1\n";
    private const string InstallMarker = "Rustriva developer preview installation v1\n";
    private const string Browser = "rustriva.exe";
    private const string Inspector = "rustriva-inspect.exe";
    private const string Marker = ".rustriva-installed";
    private const string RootMarker = ".rustriva-setup";
    private const string RealKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\Rustriva";
    private static readonly Regex ReleaseNumber = new Regex(@"\A(0|[1-9][0-9]{0,3})(\.(0|[1-9][0-9]{0,3})){2}\z");

    private readonly string root;
    private readonly string versions;
    private readonly string pending;
    private readonly string shortcut;
    private readonly string shortcutPending;
    private readonly string registryPath;
    private readonly string uninstaller;
    private readonly string stagedUninstaller;
    private readonly string extracted = AppDomain.CurrentDomain.BaseDirectory;

    private InstallWorker()
    {
        bool test = BuildInfo.TestId.Length != 0;
        root = test ? Path.Combine(Path.GetTempPath(), "RustrivaInstallerTest-" + BuildInfo.TestId)
                    : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                                   "Programs", "Rustriva");
        string programs = test ? Path.Combine(root, "Shortcuts")
                               : Environment.GetFolderPath(Environment.SpecialFolder.Programs);
        if (!Path.IsPathRooted(root) || !Path.IsPathRooted(programs))
            throw new Conflict();
        versions = Path.Combine(root, "versions");
        pending = Path.Combine(root, "pending");
        uninstaller = Path.Combine(root, "Uninstall.exe");
        stagedUninstaller = Path.Combine(root, "Uninstall.pending.exe");
        shortcut = Path.Combine(programs, "Rustriva.lnk");
        shortcutPending = Path.Combine(programs, "Rustriva Setup (in progress).lnk");
        registryPath = test ? @"Software\RustrivaInstallerTest-" + BuildInfo.TestId : RealKey;
    }

    private sealed class Conflict : Exception {}
    private sealed class Busy : Exception {}

    [STAThread]
    private static int Main(string[] args)
    {
        if (args.Length != 1 || (args[0] != "install" && args[0] != "uninstall" && args[0] != "launch"))
            return 12;

        try
        {
            string sid;
            using (WindowsIdentity identity = WindowsIdentity.GetCurrent())
                sid = identity.User.Value;
            using (var mutex = new Mutex(false, @"Global\RustrivaSetup-" + sid + BuildInfo.TestId))
            {
                try
                {
                    if (!mutex.WaitOne(0))
                        return 11;
                }
                catch (AbandonedMutexException)
                {
                    // The previous worker ended. The current shortcut still names a complete version.
                }

                try
                {
                    var worker = new InstallWorker();
                    worker.RequireBrowserClosed();
                    if (args[0] == "launch")
                        return worker.Launch();
                    return args[0] == "install" ? worker.Install() : worker.Uninstall();
                }
                finally
                {
                    mutex.ReleaseMutex();
                }
            }
        }
        catch (Busy) { return 11; }
        catch (Conflict) { return 12; }
        catch (IOException) { return 13; }
        catch (UnauthorizedAccessException) { return 13; }
        catch (System.Security.SecurityException) { return 13; }
        catch (COMException) { return 13; }
    }

    private void RequireBrowserClosed()
    {
        if (BuildInfo.TestId.Length != 0)
            return;
        int session;
        using (Process self = Process.GetCurrentProcess())
            session = self.SessionId;
        foreach (string executable in new[] { Browser, Inspector })
        {
            Process[] processes = Process.GetProcessesByName(Path.GetFileNameWithoutExtension(executable));
            try
            {
                foreach (Process process in processes)
                {
                    try
                    {
                        if (process.SessionId == session)
                            throw new Busy();
                    }
                    catch (InvalidOperationException)
                    {
                        // The process exited before its session could be read.
                    }
                }
            }
            finally
            {
                foreach (Process process in processes)
                    process.Dispose();
            }
        }
    }

    private int Install()
    {
        CheckInstallPaths();
        using (RegistryKey existing = OpenRegistration())
        {
            Version previous = ReadShortcutVersion(shortcut);
            if (previous == null && existing != null)
                previous = ParseVersion(existing.GetValue("DisplayVersion") as string);
            if (previous != null && previous > new Version(BuildInfo.Version))
                return 10;

            var oldValues = new Dictionary<string, object>();
            if (existing != null)
                foreach (string name in existing.GetValueNames())
                    oldValues.Add(name, existing.GetValue(name, null, RegistryValueOptions.DoNotExpandEnvironmentNames));

            RemovePendingShortcut();
            ClaimRoot();
            string release = Path.Combine(versions, BuildInfo.Version);
            bool newRelease = false;
            bool newUninstaller = false;
            bool registrationChanged = false;
            try
            {
                ClearVersion(pending);
                if (Directory.Exists(pending))
                    throw new Conflict();
                DeleteFile(stagedUninstaller);
                Directory.CreateDirectory(versions);
                if (!Directory.Exists(release))
                {
                    Directory.CreateDirectory(pending);
                    foreach (string name in BuildInfo.Files.Keys)
                        File.Copy(Path.Combine(extracted, "payload", name), Path.Combine(pending, name));
                    VerifyPayload(pending);
                    Directory.Move(pending, release);
                    newRelease = true;
                }
                else
                {
                    // Repair shell entry points only when this version is the exact same archive.
                    VerifyPayload(release);
                }

                if (!File.Exists(uninstaller))
                {
                    File.Copy(Path.Combine(extracted, "Uninstall.exe"), stagedUninstaller);
                    File.Move(stagedUninstaller, uninstaller);
                    newUninstaller = true;
                }
                string target = Path.Combine(release, Browser);
                Directory.CreateDirectory(Path.GetDirectoryName(shortcut));
                WriteShortcut(target);
                RequireBrowserClosed();
                registrationChanged = true;
                Register(target);

                // This is the activation point. The previous shortcut stays usable until it succeeds.
                if (File.Exists(shortcut))
                    File.Replace(shortcutPending, shortcut, null);
                else
                    File.Move(shortcutPending, shortcut);
                return 0;
            }
            catch
            {
                if (registrationChanged)
                    RestoreRegistration(oldValues);
                DeleteFile(shortcutPending);
                DeleteFile(stagedUninstaller);
                ClearVersion(pending);
                if (newRelease)
                    ClearVersion(release);
                if (newUninstaller)
                    DeleteFile(uninstaller);
                RemoveEmptyDirectory(versions);
                if (BuildInfo.TestId.Length != 0)
                    RemoveEmptyDirectory(Path.GetDirectoryName(shortcut));
                RemoveEmptyRoot();
                throw;
            }
        }
    }

    private int Uninstall()
    {
        CheckInstallPaths();
        using (RegistryKey registration = OpenRegistration())
        {
            ReadShortcutVersion(shortcut);
            if (!Directory.Exists(root))
                return 0;
            RequireOwnedRoot();
            var releases = new List<string>();
            if (Directory.Exists(versions))
            {
                foreach (string directory in Directory.GetDirectories(versions))
                {
                    if (ParseVersion(Path.GetFileName(directory)) == null)
                        continue;
                    CheckPath(directory);
                    if (HasMarker(Path.Combine(directory, Marker), InstallMarker))
                        releases.Add(directory);
                }
            }

            // Detect in-use files before touching shell registration or deleting any payload.
            releases.Add(pending);
            foreach (string release in releases)
                CheckRemovable(release);
            RequireBrowserClosed();
            foreach (string release in releases)
                ClearVersion(release);
            RemovePendingShortcut();
            DeleteFile(shortcut);
            RemoveEmptyDirectory(versions);
            if (BuildInfo.TestId.Length != 0)
                RemoveEmptyDirectory(Path.GetDirectoryName(shortcut));
            DeleteFile(stagedUninstaller);
            DeleteFile(uninstaller); // NSIS runs its uninstaller from a temporary copy.
            if (BuildInfo.TestId.Length != 0)
                DeleteFile(Path.Combine(root, ".test-open-request"));
            if (registration != null)
                Registry.CurrentUser.DeleteSubKey(registryPath, false);
            RemoveEmptyRoot();
            return 0;
        }
    }

    private int Launch()
    {
        CheckInstallPaths();
        if (ReadShortcutVersion(shortcut) != new Version(BuildInfo.Version))
            throw new Conflict();
        string release = Path.Combine(versions, BuildInfo.Version);
        VerifyPayload(release);
        if (BuildInfo.TestId.Length != 0)
        {
            string requested = Path.Combine(root, ".test-open-request");
            CheckPath(requested);
            File.WriteAllText(requested, "Rustriva open requested\n", Encoding.ASCII);
            return 0;
        }

        using (WindowsIdentity identity = WindowsIdentity.GetCurrent())
            if (new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator))
                throw new Conflict();
        using (Process.Start(new ProcessStartInfo(Path.Combine(release, Browser))
        {
            WorkingDirectory = release,
            UseShellExecute = false,
        })) {}
        return 0;
    }

    private void CheckInstallPaths()
    {
        foreach (string path in new[] { root, versions, pending, shortcut, shortcutPending,
                                       uninstaller, stagedUninstaller })
            CheckPath(path);
    }

    private void ClaimRoot()
    {
        if (Directory.Exists(root) && Directory.GetFileSystemEntries(root).Length != 0)
        {
            RequireOwnedRoot();
            return;
        }
        Directory.CreateDirectory(root);
        using (var stream = new FileStream(Path.Combine(root, RootMarker), FileMode.CreateNew))
        {
            byte[] marker = Encoding.ASCII.GetBytes(SetupFormat);
            stream.Write(marker, 0, marker.Length);
            stream.Flush(true);
        }
    }

    private void RequireOwnedRoot()
    {
        if (!HasMarker(Path.Combine(root, RootMarker), SetupFormat))
            throw new Conflict();
    }

    private void RemoveEmptyRoot()
    {
        if (Directory.Exists(root)
            && Directory.GetFileSystemEntries(root).Length == 1
            && HasMarker(Path.Combine(root, RootMarker), SetupFormat))
        {
            DeleteFile(Path.Combine(root, RootMarker));
            RemoveEmptyDirectory(root);
        }
    }

    private static bool HasMarker(string path, string marker)
    {
        CheckPath(path);
        var file = new FileInfo(path);
        return file.Exists && file.Length == marker.Length
            && File.ReadAllText(path, Encoding.ASCII) == marker;
    }

    private static void CheckPath(string path)
    {
        for (string part = path; !String.IsNullOrEmpty(part); part = Path.GetDirectoryName(part))
        {
            try
            {
                if ((File.GetAttributes(part) & FileAttributes.ReparsePoint) != 0)
                    throw new Conflict();
            }
            catch (FileNotFoundException) {}
            catch (DirectoryNotFoundException) {}
        }
    }

    private static void VerifyPayload(string directory)
    {
        using (var sha256 = SHA256.Create())
        {
            foreach (var file in BuildInfo.Files)
            {
                string path = Path.Combine(directory, file.Key);
                CheckPath(path);
                if (!File.Exists(path))
                    throw new Conflict();
                using (FileStream stream = File.OpenRead(path))
                {
                    string actual = BitConverter.ToString(sha256.ComputeHash(stream)).Replace("-", "");
                    if (!String.Equals(actual, file.Value, StringComparison.OrdinalIgnoreCase))
                        throw new Conflict();
                }
            }
        }
    }

    private static void CheckRemovable(string directory)
    {
        foreach (string name in BuildInfo.Files.Keys)
        {
            string path = Path.Combine(directory, name);
            CheckPath(path);
            if (!File.Exists(path))
                continue;
            try
            {
                // Opening for write detects executable mappings and exclusive handles. No bytes are written.
                using (FileStream stream = new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) {}
            }
            catch (IOException) { throw new Busy(); }
        }
    }

    private static void ClearVersion(string directory)
    {
        foreach (string name in BuildInfo.Files.Keys)
            if (name != Marker)
                DeleteFile(Path.Combine(directory, name));
        DeleteFile(Path.Combine(directory, Marker));
        RemoveEmptyDirectory(directory);
    }

    private static void DeleteFile(string path)
    {
        CheckPath(path);
        if (File.Exists(path))
            File.Delete(path);
    }

    private static void RemoveEmptyDirectory(string directory)
    {
        CheckPath(directory);
        if (Directory.Exists(directory) && Directory.GetFileSystemEntries(directory).Length == 0)
            Directory.Delete(directory);
    }

    private static Version ParseVersion(string value)
    {
        return value != null && ReleaseNumber.IsMatch(value) ? new Version(value) : null;
    }

    private static bool SamePath(string first, string second)
    {
        return String.Equals(first, second, StringComparison.OrdinalIgnoreCase);
    }

    private Version ReadShortcutVersion(string path)
    {
        if (!File.Exists(path))
            return null;
        if (!Directory.Exists(root))
            throw new Conflict();
        RequireOwnedRoot();
        string target = UseShortcut(path, link => (string)link.TargetPath);
        if (String.IsNullOrEmpty(target))
            throw new Conflict();
        string directory = Path.GetDirectoryName(target);
        Version version = ParseVersion(Path.GetFileName(directory));
        if (version == null || !SamePath(directory, Path.Combine(versions, version.ToString()))
            || !SamePath(target, Path.Combine(directory, Browser)))
            throw new Conflict();
        return version;
    }

    private void RemovePendingShortcut()
    {
        ReadShortcutVersion(shortcutPending);
        DeleteFile(shortcutPending);
    }

    private void WriteShortcut(string target)
    {
        UseShortcut(shortcutPending, link =>
        {
            link.TargetPath = target;
            link.WorkingDirectory = Path.GetDirectoryName(target);
            link.Description = "Rustriva Developer Preview";
            link.Save();
            return true;
        });
    }

    private static T UseShortcut<T>(string path, Func<dynamic, T> operation)
    {
        var shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell", true));
        try
        {
            object shortcut = ((dynamic)shell).CreateShortcut(path);
            try { return operation(shortcut); }
            finally { Marshal.FinalReleaseComObject(shortcut); }
        }
        finally { Marshal.FinalReleaseComObject(shell); }
    }

    private RegistryKey OpenRegistration()
    {
        RegistryKey key = Registry.CurrentUser.OpenSubKey(registryPath);
        if (key == null || SamePath(key.GetValue("InstallLocation") as string, root)
            || key.ValueCount == 0)
            return key;
        key.Dispose();
        throw new Conflict();
    }

    private void Register(string target)
    {
        using (RegistryKey key = Registry.CurrentUser.CreateSubKey(registryPath))
        {
            key.SetValue("InstallLocation", root);
            key.SetValue("DisplayName", "Rustriva Developer Preview");
            key.SetValue("DisplayVersion", BuildInfo.Version);
            key.SetValue("Publisher", "Rustriva");
            key.SetValue("DisplayIcon", target);
            key.SetValue("UninstallString", "\"" + uninstaller + "\"");
            key.SetValue("QuietUninstallString", "\"" + uninstaller + "\" /S");
            key.SetValue("NoModify", 1);
            key.SetValue("NoRepair", 1);
        }
    }

    private void RestoreRegistration(Dictionary<string, object> values)
    {
        if (values.Count == 0)
        {
            Registry.CurrentUser.DeleteSubKey(registryPath, false);
            return;
        }
        using (RegistryKey key = Registry.CurrentUser.OpenSubKey(registryPath, true))
        {
            foreach (string name in key.GetValueNames())
                if (!values.ContainsKey(name))
                    key.DeleteValue(name, false);
            foreach (var value in values)
                key.SetValue(value.Key, value.Value);
        }
    }
}
