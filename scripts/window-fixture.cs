// Isolated two-window desktop test. No interaction with other applications.
using System;
using System.Diagnostics;
using System.IO;
using System.Windows.Forms;

static class WindowFixture {
    [STAThread]
    static void Main() {
        string root = Environment.GetEnvironmentVariable("FLOWGO_FIXTURE");
        if (String.IsNullOrEmpty(root) || !File.Exists(Path.Combine(root, "window-test.flag"))) return;
        string token = Process.GetCurrentProcess().Id.ToString();
        var alpha = new Form { Text = "FlowFixture Alpha", Width = 320, Height = 150 };
        var beta = new Form { Text = "FlowFixture Beta", Width = 320, Height = 150 };
        int count = 2;
        FormClosedEventHandler closed = delegate { if (--count == 0) Application.ExitThread(); };
        alpha.FormClosed += closed;
        beta.FormClosed += closed;
        var timer = new Timer { Interval = 100 };
        var elapsed = Stopwatch.StartNew();
        timer.Tick += delegate {
            if (elapsed.Elapsed.TotalSeconds > 90 || File.Exists(Path.Combine(root, "end.flag"))) {
                Application.ExitThread();
                return;
            }
            if (!beta.IsDisposed && File.Exists(Path.Combine(root, "rename.flag"))) beta.Text = "FlowFixture Updated";
        };
        alpha.Show();
        beta.WindowState = FormWindowState.Minimized;
        beta.Show();
        timer.Start();
        File.WriteAllText(Path.Combine(root, "ready-" + token + ".txt"), token);
        Application.Run();
        timer.Dispose();
        File.WriteAllText(Path.Combine(root, "done-" + token + ".txt"), token);
    }
}
