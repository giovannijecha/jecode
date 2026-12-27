[CmdletBinding()]
param(
    [string] $InstallRoot,
    [string] $BinaryPath,
    [switch] $NoPath
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT -or
    [Environment]::OSVersion.Version.Build -lt 17763 -or
    [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
    throw 'INSTALL.ps1 requires Windows x64 build 17763 or newer.'
}
if ([string]::IsNullOrWhiteSpace($BinaryPath)) {
    $BinaryPath = Join-Path $PSScriptRoot 'jecode.exe'
}
if (-not (Test-Path -LiteralPath $BinaryPath -PathType Leaf)) {
    throw 'This installer needs the prebuilt jecode.exe supplied in the platform package. Building from source is a separate developer operation.'
}
$BinaryPath = (Resolve-Path -LiteralPath $BinaryPath).Path
& $BinaryPath --version
if ($LASTEXITCODE -ne 0) { throw 'The supplied executable could not start.' }
if ([string]::IsNullOrWhiteSpace($InstallRoot)) {
    if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        throw 'LOCALAPPDATA is unavailable. Supply an absolute -InstallRoot directory.'
    }
    $InstallRoot = Join-Path $env:LOCALAPPDATA 'Jecode'
}
if (-not [IO.Path]::IsPathRooted($InstallRoot)) {
    throw 'InstallRoot must be an absolute directory path.'
}
$InstallRoot = [IO.Path]::GetFullPath($InstallRoot)
if (-not $NoPath -and $InstallRoot.Contains(';')) {
    throw 'InstallRoot contains a PATH separator. Choose another directory or use -NoPath.'
}
$binaryDirectory = Join-Path $InstallRoot 'bin'
$installedBinary = Join-Path $binaryDirectory 'jecode.exe'
$ownerFile = Join-Path $InstallRoot '.jecode-install'
$ownerValue = 'Jecode local Rust installation'

if (Test-Path -LiteralPath $ownerFile) {
    if ([IO.File]::ReadAllText($ownerFile).Trim() -ne $ownerValue) {
        throw "The installation marker in $InstallRoot belongs to another installation. Choose another -InstallRoot."
    }
} elseif (Test-Path -LiteralPath $installedBinary) {
    throw "An unrecognized jecode.exe already exists in $binaryDirectory. Choose another -InstallRoot."
}

[IO.Directory]::CreateDirectory($binaryDirectory) | Out-Null
if (-not [IO.File]::Exists($ownerFile)) {
    $markerStage = Join-Path $InstallRoot ('.jecode-marker-' + [Guid]::NewGuid().ToString('N'))
    $markerOwned = $false
    try {
        $markerStream = [IO.File]::Open($markerStage, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        $markerOwned = $true
        try {
            $markerBytes = [Text.Encoding]::UTF8.GetBytes($ownerValue + [Environment]::NewLine)
            $markerStream.Write($markerBytes, 0, $markerBytes.Length)
            $markerStream.Flush($true)
        } finally { $markerStream.Dispose() }
        [IO.File]::Move($markerStage, $ownerFile)
    } finally {
        if ($markerOwned -and [IO.File]::Exists($markerStage)) { [IO.File]::Delete($markerStage) }
    }
}
if (-not $BinaryPath.Equals($installedBinary, [StringComparison]::OrdinalIgnoreCase)) {
    $stagedBinary = Join-Path $binaryDirectory ('jecode-' + [Guid]::NewGuid().ToString('N') + '.exe')
    $stageOwned = $false
    try {
        $stageStream = [IO.File]::Open($stagedBinary, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        $stageOwned = $true
        try {
            $sourceStream = [IO.File]::OpenRead($BinaryPath)
            try { $sourceStream.CopyTo($stageStream) } finally { $sourceStream.Dispose() }
            $stageStream.Flush($true)
        } finally { $stageStream.Dispose() }
        & $stagedBinary --version
        if ($LASTEXITCODE -ne 0) { throw 'The staged executable could not start.' }
        if (Test-Path -LiteralPath $installedBinary) {
            [IO.File]::Replace($stagedBinary, $installedBinary, [NullString]::Value)
        } else {
            [IO.File]::Move($stagedBinary, $installedBinary)
        }
    } finally {
        if ($stageOwned -and [IO.File]::Exists($stagedBinary)) { [IO.File]::Delete($stagedBinary) }
    }
}
& $installedBinary --version
if ($LASTEXITCODE -ne 0) {
    throw 'The installed executable could not start. The PATH was left unchanged.'
}

function Add-DirectoryFirst {
    param([string] $ExistingPath, [string] $Directory, [switch] $ExpandEntries)
    if (-not $ExistingPath) { return $Directory }
    $target = $Directory.TrimEnd('\')
    # Split only outside quotes. Preserve even empty entries and an unmatched quoted tail.
    $quoted = $false
    $start = 0
    $remaining = @(for ($i = 0; $i -le $ExistingPath.Length; $i++) {
        if ($i -lt $ExistingPath.Length) {
            if ($ExistingPath[$i] -eq '"') { $quoted = -not $quoted }
            if ($quoted -or $ExistingPath[$i] -ne ';') { continue }
        }
        $entry = $ExistingPath.Substring($start, $i - $start)
        $start = $i + 1
        if ($quoted) { $entry; continue }
        $normalized = $entry.Trim().Trim('"')
        if ($ExpandEntries) { $normalized = [Environment]::ExpandEnvironmentVariables($normalized) }
        if (-not $normalized.TrimEnd('\').Equals($target, [StringComparison]::OrdinalIgnoreCase)) {
            $entry
        }
    })
    (@($Directory) + @($remaining)) -join ';'
}

function Add-RegistryPathDirectory {
    param([Microsoft.Win32.RegistryKey] $Key, [string] $Directory)
    $existing = $Key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $kind = [Microsoft.Win32.RegistryValueKind]::String
    if ($null -ne $existing) { $kind = $Key.GetValueKind('Path') }
    $expand = $kind -eq [Microsoft.Win32.RegistryValueKind]::ExpandString
    if (-not $expand -and $kind -ne [Microsoft.Win32.RegistryValueKind]::String) {
        throw 'The user PATH registry value is not a string. It was left unchanged.'
    }
    $updated = Add-DirectoryFirst -ExistingPath $existing -Directory $Directory -ExpandEntries:$expand
    if ($updated -ceq $existing) { return $false }
    $Key.SetValue('Path', $updated, $kind)
    return $true
}

function Send-EnvironmentChanged {
    # RegistryKey.SetValue does not broadcast WM_SETTINGCHANGE as Environment.SetEnvironmentVariable does.
    if (-not ('Jecode.Installer.EnvironmentChange' -as [type])) {
        Add-Type -Namespace Jecode.Installer -Name EnvironmentChange -MemberDefinition @'
    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, UIntPtr wParam,
        string setting, uint flags, uint timeout, out UIntPtr result);

    public static void Notify() {
        const int HWND_BROADCAST = 0xffff, WM_SETTINGCHANGE = 0x001a, SMTO_ABORTIFHUNG = 2;
        UIntPtr result;
        SendMessageTimeoutW(new IntPtr(HWND_BROADCAST), WM_SETTINGCHANGE, UIntPtr.Zero,
            "Environment", SMTO_ABORTIFHUNG, 1000, out result);
    }
'@
    }
    [Jecode.Installer.EnvironmentChange]::Notify()
}

if ($NoPath) {
    Write-Host "Installed: $installedBinary"
    Write-Host 'PATH was left unchanged.'
} else {
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    try {
        $changed = Add-RegistryPathDirectory -Key $key -Directory $binaryDirectory
    } finally { $key.Dispose() }
    if ($changed) { Send-EnvironmentChanged }
    $env:Path = Add-DirectoryFirst -ExistingPath $env:Path -Directory $binaryDirectory -ExpandEntries
    $resolvedCommand = Get-Command jecode -ErrorAction Stop
    if ($resolvedCommand.CommandType -ne 'Application' -or $resolvedCommand.Source -ne $installedBinary) {
        Write-Warning "Another command overrides jecode: $($resolvedCommand.Source). Run $installedBinary directly or adjust your shell configuration."
    }
    Write-Host "Installed: $installedBinary"
    Write-Host 'This terminal is ready. Reopen other terminals to refresh their PATH.'
    Write-Host 'Open a project directory and run: jecode'
}
