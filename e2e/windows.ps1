# What a person does to a window that WebDriver cannot, on Windows; x11.py is the
# same for Linux. Reads one command per line, its parts separated by tabs, and
# answers each with a line, `ok`, perhaps with more after it, or `error: ...`:
#
#     close TITLE             as the close button does
#     wait TITLE              until there is such a window
#     type TITLE TEXT         puts the text in the file dialog's field, then presses its button
#     explorer FOLDER FILE    until Explorer shows the folder; answers if the file is selected in it
#     close-explorer FOLDER   closes its windows with that folder
#     screen FILE             a picture of the whole screen

$ErrorActionPreference = 'Stop'

Add-Type @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

public static class Win {
    delegate bool Each(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, Each each, IntPtr data);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr dialog, int id);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageW(IntPtr window, uint message, IntPtr w, string l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageW(IntPtr window, uint message, IntPtr w, StringBuilder l);

    /// The visible window of the app with this title, or zero.
    public static IntPtr Find(string title) {
        var ids = new HashSet<uint>();
        foreach (var process in Process.GetProcessesByName("easymesh")) ids.Add((uint)process.Id);
        var found = IntPtr.Zero;
        EnumWindows((window, data) => {
            uint id;
            GetWindowThreadProcessId(window, out id);
            if (!ids.Contains(id) || !IsWindowVisible(window)) return true;
            var text = new StringBuilder(512);
            GetWindowTextW(window, text, text.Capacity);
            if (text.ToString() != title) return true;
            found = window;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    /// The field for a name: 1148 in a dialog for files, 1152 in one for folders.
    public static IntPtr Field(IntPtr dialog) {
        var found = IntPtr.Zero;
        EnumChildWindows(dialog, (window, data) => {
            var name = new StringBuilder(64);
            GetClassNameW(window, name, name.Capacity);
            var id = GetDlgCtrlID(window);
            if (name.ToString() != "Edit" || (id != 1148 && id != 1152) || !IsWindowVisible(window)) return true;
            found = window;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    public static void SetText(IntPtr window, string text) { SendMessageW(window, 0x000C, IntPtr.Zero, text); }

    public static string GetText(IntPtr window) {
        var text = new StringBuilder(1024);
        SendMessageW(window, 0x000D, (IntPtr)text.Capacity, text);
        return text.ToString();
    }
}
'@

function Wait-For([string]$what, [scriptblock]$ask, [int]$seconds = 20) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        $answer = & $ask
        if ($answer) { return $answer }
        Start-Sleep -Milliseconds 50
    }
    throw "waited $seconds s for $what"
}

function Wait-Window([string]$title) {
    Wait-For "a window called $title" { $w = [Win]::Find($title); if ($w -ne [IntPtr]::Zero) { $w } }
}

function Write-InDialog([string]$title, [string]$text) {
    $dialog = Wait-Window $title
    $field = Wait-For "the field in $title" { $f = [Win]::Field($dialog); if ($f -ne [IntPtr]::Zero) { $f } }
    # The dialog fills itself in for a moment after it is shown.
    Start-Sleep -Milliseconds 1000
    [Win]::SetText($field, $text)
    Start-Sleep -Milliseconds 300
    $now = [Win]::GetText($field)
    if ($now -ne $text) { throw "the field in $title holds '$now'" }
    # BM_CLICK on the button that Enter presses.
    [void][Win]::PostMessageW([Win]::GetDlgItem($dialog, 1), 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero)
    [void](Wait-For "$title to close" { -not [Win]::IsWindowVisible($dialog) })
}

$shell = New-Object -ComObject Shell.Application

function Get-Folder([object]$window) {
    # It may still be opening.
    try { $window.Document.Folder.Self.Path } catch { '' }
}

function Get-Explorer([string]$folder) {
    @($shell.Windows()) | Where-Object { $_ -and (Get-Folder $_) -eq $folder }
}

function Wait-Explorer([string]$folder, [string]$file) {
    try {
        [void](Wait-For $folder { Get-Explorer $folder } 40)
    } catch {
        $others = @($shell.Windows()) | ForEach-Object { Get-Folder $_ }
        throw "Explorer does not show $folder but: $($others -join ', ')"
    }
    # The file is selected a while after the folder is shown.
    Start-Sleep -Seconds 3
    $windows = @(Get-Explorer $folder)
    $selected = $windows | ForEach-Object { $_.Document.SelectedItems() } | ForEach-Object { $_.Path }
    if ($selected -contains $file) { $state = 'selected' } else { $state = 'not selected' }
    "$state in $($windows.Count) window(s)"
}

function Save-Screen([string]$file) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $picture = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
    $graphics = [System.Drawing.Graphics]::FromImage($picture)
    $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $picture.Save($file)
}

while ($null -ne ($line = [Console]::In.ReadLine())) {
    $command, $first, $second = $line -split "`t"
    try {
        $answer = ''
        switch ($command) {
            'close' { [void][Win]::PostMessageW((Wait-Window $first), 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) }
            'wait' { [void](Wait-Window $first) }
            'type' { Write-InDialog $first $second }
            'explorer' { $answer = Wait-Explorer $first $second }
            'close-explorer' { Get-Explorer $first | ForEach-Object { $_.Quit() } }
            'screen' { Save-Screen $first }
            default { throw "there is no command $command" }
        }
        [Console]::Out.WriteLine("ok $answer".Trim())
    } catch {
        [Console]::Out.WriteLine("error: $($_.Exception.Message -replace '\s+', ' ')")
    }
}
