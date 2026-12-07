using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.ServiceProcess;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using Microsoft.Win32.SafeHandles;

namespace OpenBotCode.RemoteDesktop
{
    internal static class Layout
    {
        public const string ServiceName = "OpenBotCodeRemoteDesktop";

        public static string InstallDirectory
        {
            get { return AppDomain.CurrentDomain.BaseDirectory.TrimEnd('\\'); }
        }

        public static string SunshineExecutable
        {
            get { return Path.Combine(InstallDirectory, "runtime", "sunshine.exe"); }
        }

        public static string StateDirectory
        {
            get
            {
                return Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
                    "OpenBot Code",
                    "Remote Desktop");
            }
        }

        public static string State(string name)
        {
            return Path.Combine(StateDirectory, name);
        }
    }

    internal sealed class StartRequest
    {
        private static readonly Regex Key = new Regex("^[a-z_]{1,32}$");
        private static readonly Regex Value = new Regex("^[A-Za-z0-9 _.:\\\\{}\\-]{0,200}$");
        private static readonly Regex UserName = new Regex("^[A-Za-z0-9_-]{1,64}$");
        private static readonly Regex Hex = new Regex("^[A-Fa-f0-9]{16,128}$");
        private static readonly HashSet<string> AllowedKeys = new HashSet<string>(StringComparer.Ordinal)
        {
            "port", "output_name", "encoder", "stream_audio", "audio_sink", "virtual_sink"
        };

        public readonly Dictionary<string, string> Settings = new Dictionary<string, string>(StringComparer.Ordinal);
        public string UserNameValue;
        public string Salt;
        public string Hash;
        public int OwnerProcessId;

        public static StartRequest Parse(string[] args)
        {
            var request = new StartRequest();
            for (var index = 0; index + 1 < args.Length; index += 2)
            {
                var name = args[index];
                var value = args[index + 1];
                if (name == "--user") request.UserNameValue = Require(UserName, value, name);
                else if (name == "--salt") request.Salt = Require(Hex, value, name);
                else if (name == "--hash") request.Hash = Require(Hex, value, name);
                else if (name == "--owner") request.OwnerProcessId = int.Parse(Require(new Regex("^[0-9]{1,10}$"), value, name));
                else if (name == "--set")
                {
                    var split = value.IndexOf('=');
                    if (split <= 0) throw new ArgumentException("A setting has no value.");
                    var key = Require(Key, value.Substring(0, split), name);
                    if (!AllowedKeys.Contains(key)) throw new ArgumentException("The setting " + key + " is not allowed.");
                    request.Settings[key] = Require(Value, value.Substring(split + 1), key);
                }
                else throw new ArgumentException("Unknown argument " + name + ".");
            }
            if (args.Length % 2 != 0) throw new ArgumentException("An argument has no value.");
            if (request.UserNameValue == null || request.Salt == null || request.Hash == null || request.OwnerProcessId <= 0)
                throw new ArgumentException("The start request is not complete.");
            string port;
            int portNumber;
            if (!request.Settings.TryGetValue("port", out port) || !int.TryParse(port, out portNumber) || portNumber < 1024 || portNumber > 65000)
                throw new ArgumentException("The port is not valid.");
            return request;
        }

        private static string Require(Regex pattern, string value, string name)
        {
            if (value == null || !pattern.IsMatch(value)) throw new ArgumentException("The value of " + name + " is not valid.");
            return value;
        }

        public void WriteFiles()
        {
            var owner = Directory.GetAccessControl(Layout.StateDirectory).GetOwner(typeof(SecurityIdentifier));
            if (owner == null || (owner.Value != "S-1-5-18" && owner.Value != "S-1-5-32-544"))
                throw new UnauthorizedAccessException("The state folder is not owned by the system.");
            var lines = new List<string>
            {
                "sunshine_name = CodeBot Remote Desktop",
                "upnp = disabled",
                "origin_web_ui_allowed = pc",
                "address_family = ipv4",
                "bind_address = 127.0.0.1",
                "credentials_file = " + Layout.State("sunshine-credentials.json"),
                "file_state = " + Layout.State("sunshine-state.json"),
                "file_apps = " + Layout.State("sunshine-apps.json"),
                "pkey = " + Layout.State("sunshine-key.pem"),
                "cert = " + Layout.State("sunshine-cert.pem"),
                "log_path = " + Layout.State("sunshine.log")
            };
            if (!Settings.ContainsKey("stream_audio")) lines.Add("stream_audio = disabled");
            foreach (var setting in Settings) lines.Add(setting.Key + " = " + setting.Value);
            File.WriteAllText(Layout.State("sunshine.conf"), string.Join("\n", lines) + "\n", new UTF8Encoding(false));
            File.WriteAllText(
                Layout.State("sunshine-apps.json"),
                "{\"env\":{},\"apps\":[{\"name\":\"Desktop\",\"image_path\":\"desktop.png\"}]}\n",
                new UTF8Encoding(false));
            File.WriteAllText(
                Layout.State("sunshine-credentials.json"),
                "{\"username\":\"" + UserNameValue + "\",\"salt\":\"" + Salt + "\",\"password\":\"" + Hash + "\"}",
                new UTF8Encoding(false));
        }
    }

    internal static class Native
    {
        public const uint NoSession = 0xFFFFFFFF;
        public const uint Synchronize = 0x00100000;
        public const uint TokenAllAccess = 0xF01FF;
        public const uint CreateUnicodeEnvironment = 0x00000400;
        public const uint CreateNoWindow = 0x08000000;
        public const int StartfUseStdHandles = 0x00000100;
        public const uint GenericWrite = 0x40000000;
        public const uint FileShareReadWrite = 0x00000003;
        public const uint CreateAlways = 2;

        [StructLayout(LayoutKind.Sequential)]
        public struct SecurityAttributes
        {
            public int Length;
            public IntPtr Descriptor;
            public bool InheritHandle;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        public struct StartupInfo
        {
            public int cb;
            public string lpReserved;
            public string lpDesktop;
            public string lpTitle;
            public int dwX;
            public int dwY;
            public int dwXSize;
            public int dwYSize;
            public int dwXCountChars;
            public int dwYCountChars;
            public int dwFillAttribute;
            public int dwFlags;
            public short wShowWindow;
            public short cbReserved2;
            public IntPtr lpReserved2;
            public IntPtr hStdInput;
            public IntPtr hStdOutput;
            public IntPtr hStdError;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct ProcessInformation
        {
            public IntPtr hProcess;
            public IntPtr hThread;
            public int dwProcessId;
            public int dwThreadId;
        }

        [DllImport("kernel32.dll")]
        public static extern uint WTSGetActiveConsoleSessionId();

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern IntPtr GetCurrentProcess();

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern IntPtr OpenProcess(uint access, bool inherit, int processId);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool CloseHandle(IntPtr handle);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool TerminateProcess(IntPtr process, uint exitCode);

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        public static extern IntPtr CreateFileW(
            string name, uint access, uint share, ref SecurityAttributes attributes, uint disposition, uint flags, IntPtr template);

        [DllImport("advapi32.dll", SetLastError = true)]
        public static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);

        [DllImport("advapi32.dll", SetLastError = true)]
        public static extern bool DuplicateTokenEx(
            IntPtr token, uint access, IntPtr attributes, int impersonationLevel, int tokenType, out IntPtr duplicate);

        [DllImport("advapi32.dll", SetLastError = true)]
        public static extern bool SetTokenInformation(IntPtr token, int informationClass, ref uint value, int length);

        [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        public static extern bool CreateProcessAsUserW(
            IntPtr token,
            string application,
            StringBuilder commandLine,
            IntPtr processAttributes,
            IntPtr threadAttributes,
            bool inheritHandles,
            uint flags,
            IntPtr environment,
            string currentDirectory,
            ref StartupInfo startup,
            out ProcessInformation information);
    }

    internal sealed class ProcessWaitHandle : WaitHandle
    {
        public ProcessWaitHandle(IntPtr handle)
        {
            SafeWaitHandle = new SafeWaitHandle(handle, true);
        }
    }

    internal sealed class SunshineProcess : IDisposable
    {
        public IntPtr Handle;
        public ProcessWaitHandle Exited;

        public static SunshineProcess Start(uint sessionId)
        {
            IntPtr ownToken;
            if (!Native.OpenProcessToken(Native.GetCurrentProcess(), Native.TokenAllAccess, out ownToken))
                throw new Win32Exception();
            IntPtr token;
            try
            {
                if (!Native.DuplicateTokenEx(ownToken, Native.TokenAllAccess, IntPtr.Zero, 2, 1, out token))
                    throw new Win32Exception();
            }
            finally
            {
                Native.CloseHandle(ownToken);
            }
            var log = IntPtr.Zero;
            var environment = IntPtr.Zero;
            try
            {
                var session = sessionId;
                if (!Native.SetTokenInformation(token, 12, ref session, sizeof(uint))) throw new Win32Exception();
                var attributes = new Native.SecurityAttributes
                {
                    Length = Marshal.SizeOf(typeof(Native.SecurityAttributes)),
                    InheritHandle = true
                };
                log = Native.CreateFileW(
                    Layout.State("sunshine-output.log"),
                    Native.GenericWrite,
                    Native.FileShareReadWrite,
                    ref attributes,
                    Native.CreateAlways,
                    0,
                    IntPtr.Zero);
                if (log == new IntPtr(-1)) throw new Win32Exception();
                var startup = new Native.StartupInfo
                {
                    cb = Marshal.SizeOf(typeof(Native.StartupInfo)),
                    lpDesktop = "winsta0\\default",
                    dwFlags = Native.StartfUseStdHandles,
                    hStdOutput = log,
                    hStdError = log
                };
                environment = EnvironmentBlock();
                var commandLine = new StringBuilder(
                    "\"" + Layout.SunshineExecutable + "\" \"" + Layout.State("sunshine.conf") + "\"");
                Native.ProcessInformation information;
                if (!Native.CreateProcessAsUserW(
                        token,
                        Layout.SunshineExecutable,
                        commandLine,
                        IntPtr.Zero,
                        IntPtr.Zero,
                        true,
                        Native.CreateUnicodeEnvironment | Native.CreateNoWindow,
                        environment,
                        Path.GetDirectoryName(Layout.SunshineExecutable),
                        ref startup,
                        out information))
                    throw new Win32Exception();
                Native.CloseHandle(information.hThread);
                return new SunshineProcess { Handle = information.hProcess, Exited = new ProcessWaitHandle(information.hProcess) };
            }
            finally
            {
                if (log != IntPtr.Zero && log != new IntPtr(-1)) Native.CloseHandle(log);
                if (environment != IntPtr.Zero) Marshal.FreeHGlobal(environment);
                Native.CloseHandle(token);
            }
        }

        private static IntPtr EnvironmentBlock()
        {
            var variables = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (System.Collections.DictionaryEntry entry in Environment.GetEnvironmentVariables())
                variables[(string)entry.Key] = (string)entry.Value;
            variables["CODEBOT_REMOTE_SETUP"] = "1";
            var block = new StringBuilder();
            foreach (var variable in variables) block.Append(variable.Key).Append('=').Append(variable.Value).Append('\0');
            block.Append('\0');
            return Marshal.StringToHGlobalUni(block.ToString());
        }

        public void Stop()
        {
            if (!Exited.WaitOne(0)) Native.TerminateProcess(Handle, 0);
            Exited.WaitOne(5000);
        }

        public void Dispose()
        {
            Exited.Dispose();
        }
    }

    internal sealed class RemoteDesktopService : ServiceBase
    {
        private readonly ManualResetEvent stopping = new ManualResetEvent(false);
        private readonly AutoResetEvent consoleChanged = new AutoResetEvent(false);
        private Thread worker;
        private ProcessWaitHandle owner;

        public RemoteDesktopService()
        {
            ServiceName = Layout.ServiceName;
            CanStop = true;
            CanShutdown = true;
            CanHandleSessionChangeEvent = true;
            AutoLog = true;
        }

        protected override void OnStart(string[] args)
        {
            var request = StartRequest.Parse(args);
            request.WriteFiles();
            var handle = Native.OpenProcess(Native.Synchronize, false, request.OwnerProcessId);
            if (handle == IntPtr.Zero) throw new Win32Exception();
            owner = new ProcessWaitHandle(handle);
            stopping.Reset();
            worker = new Thread(Run) { IsBackground = true, Name = "sunshine" };
            worker.Start();
        }

        protected override void OnStop()
        {
            stopping.Set();
            if (worker != null) worker.Join(10000);
        }

        protected override void OnShutdown()
        {
            OnStop();
        }

        protected override void OnSessionChange(SessionChangeDescription change)
        {
            if (change.Reason == SessionChangeReason.ConsoleConnect) consoleChanged.Set();
        }

        private void Run()
        {
            var failures = 0;
            try
            {
                while (!stopping.WaitOne(0))
                {
                    var session = Native.WTSGetActiveConsoleSessionId();
                    if (session == Native.NoSession)
                    {
                        if (WaitHandle.WaitAny(new WaitHandle[] { stopping, owner, consoleChanged }, 1000) < 2) break;
                        continue;
                    }
                    SunshineProcess sunshine;
                    try
                    {
                        sunshine = SunshineProcess.Start(session);
                    }
                    catch (Exception error)
                    {
                        EventLog.WriteEntry("Sunshine did not start: " + error.Message, EventLogEntryType.Error);
                        break;
                    }
                    using (sunshine)
                    {
                        var handles = new WaitHandle[] { stopping, owner, consoleChanged, sunshine.Exited };
                        var signaled = WaitHandle.WaitAny(handles);
                        while (signaled == 2 && Native.WTSGetActiveConsoleSessionId() == session) signaled = WaitHandle.WaitAny(handles);
                        sunshine.Stop();
                        if (signaled == 3)
                        {
                            failures += 1;
                            if (failures >= 3) break;
                            if (stopping.WaitOne(1000)) break;
                            continue;
                        }
                        if (signaled != 2) break;
                        failures = 0;
                    }
                }
            }
            finally
            {
                if (owner != null) owner.Dispose();
                if (!stopping.WaitOne(0)) ThreadPool.QueueUserWorkItem(delegate { Stop(); });
            }
        }
    }

    internal static class Bridge
    {
        private static readonly HashSet<string> PassedKeys = new HashSet<string>(StringComparer.Ordinal)
        {
            "port", "output_name", "encoder", "stream_audio", "audio_sink", "virtual_sink"
        };

        public static int Run(string configPath)
        {
            var settings = ReadSettings(configPath);
            string credentialsPath;
            if (!settings.TryGetValue("credentials_file", out credentialsPath))
                throw new InvalidDataException("The configuration has no credentials file.");
            var credentials = File.ReadAllText(credentialsPath);
            var arguments = new List<string>
            {
                "--user", JsonString(credentials, "username"),
                "--salt", JsonString(credentials, "salt"),
                "--hash", JsonString(credentials, "password"),
                "--owner", Process.GetCurrentProcess().Id.ToString()
            };
            foreach (var setting in settings)
            {
                if (!PassedKeys.Contains(setting.Key)) continue;
                arguments.Add("--set");
                arguments.Add(setting.Key + "=" + setting.Value);
            }
            using (var service = new ServiceController(Layout.ServiceName))
            {
                if (service.Status != ServiceControllerStatus.Stopped)
                {
                    if (service.Status != ServiceControllerStatus.StopPending) service.Stop();
                    service.WaitForStatus(ServiceControllerStatus.Stopped, TimeSpan.FromSeconds(20));
                }
                var output = Layout.State("sunshine-output.log");
                var started = DateTime.UtcNow;
                service.Start(arguments.ToArray());
                service.WaitForStatus(ServiceControllerStatus.Running, TimeSpan.FromSeconds(20));
                string certificate;
                if (settings.TryGetValue("cert", out certificate)) CopyWhenReady(Layout.State("sunshine-cert.pem"), certificate, service);
                return Follow(output, started, service);
            }
        }

        private static Dictionary<string, string> ReadSettings(string path)
        {
            var settings = new Dictionary<string, string>(StringComparer.Ordinal);
            foreach (var line in File.ReadAllLines(path))
            {
                var split = line.IndexOf('=');
                if (split <= 0) continue;
                settings[line.Substring(0, split).Trim()] = line.Substring(split + 1).Trim();
            }
            return settings;
        }

        private static string JsonString(string json, string key)
        {
            var match = Regex.Match(json, "\"" + key + "\"\\s*:\\s*\"([^\"\\\\]*)\"");
            if (!match.Success) throw new InvalidDataException("The credentials have no " + key + ".");
            return match.Groups[1].Value;
        }

        private static void CopyWhenReady(string source, string destination, ServiceController service)
        {
            for (var attempt = 0; attempt < 300; attempt += 1)
            {
                try
                {
                    if (File.Exists(source))
                    {
                        File.Copy(source, destination, true);
                        return;
                    }
                }
                catch (IOException)
                {
                }
                service.Refresh();
                if (service.Status == ServiceControllerStatus.Stopped) return;
                Thread.Sleep(100);
            }
        }

        private static int Follow(string path, DateTime started, ServiceController service)
        {
            long position = 0;
            var stdout = Console.OpenStandardOutput();
            var buffer = new byte[8192];
            while (true)
            {
                service.Refresh();
                var stopped = service.Status == ServiceControllerStatus.Stopped;
                try
                {
                    var info = new FileInfo(path);
                    if (info.Exists && info.LastWriteTimeUtc >= started.AddSeconds(-2))
                    {
                        if (info.Length < position) position = 0;
                        using (var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                        {
                            stream.Seek(position, SeekOrigin.Begin);
                            int read;
                            while ((read = stream.Read(buffer, 0, buffer.Length)) > 0)
                            {
                                stdout.Write(buffer, 0, read);
                                position += read;
                            }
                            stdout.Flush();
                        }
                    }
                }
                catch (IOException)
                {
                }
                if (stopped) return 1;
                Thread.Sleep(250);
            }
        }
    }

    internal static class Uninstaller
    {
        public static int Run()
        {
            if (!new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator))
            {
                Console.Error.WriteLine("CodeBot: removing the locked-screen helper needs administrator rights.");
                return 5;
            }
            foreach (var service in ServiceController.GetServices())
            {
                using (service)
                {
                    if (service.ServiceName != Layout.ServiceName) continue;
                    if (service.Status != ServiceControllerStatus.Stopped)
                    {
                        if (service.Status != ServiceControllerStatus.StopPending) service.Stop();
                        service.WaitForStatus(ServiceControllerStatus.Stopped, TimeSpan.FromSeconds(20));
                    }
                }
            }
            var delete = Process.Start(new ProcessStartInfo("sc.exe", "delete " + Layout.ServiceName)
            {
                CreateNoWindow = true,
                UseShellExecute = false
            });
            delete.WaitForExit();
            if (Directory.Exists(Layout.StateDirectory)) Directory.Delete(Layout.StateDirectory, true);
            var install = Layout.InstallDirectory;
            if (!install.EndsWith("\\OpenBot Code Remote Desktop", StringComparison.OrdinalIgnoreCase)) return 0;
            Process.Start(new ProcessStartInfo(
                Path.Combine(Environment.SystemDirectory, "cmd.exe"),
                "/d /c ping -n 3 127.0.0.1 >nul & rmdir /s /q \"" + install + "\"")
            {
                CreateNoWindow = true,
                UseShellExecute = false,
                WorkingDirectory = Environment.SystemDirectory
            });
            return 0;
        }
    }

    internal static class Program
    {
        public static int Main(string[] args)
        {
            if (args.Length == 2 && args[0] == "bridge")
            {
                try
                {
                    return Bridge.Run(args[1]);
                }
                catch (Exception error)
                {
                    Console.Error.WriteLine("CodeBot: the locked-screen helper did not start Sunshine (" + error.Message + ").");
                    return 2;
                }
            }
            if (args.Length == 1 && args[0] == "uninstall") return Uninstaller.Run();
            if (args.Length == 1 && args[0] == "version")
            {
                Console.WriteLine("1");
                return 0;
            }
            ServiceBase.Run(new RemoteDesktopService());
            return 0;
        }
    }
}
