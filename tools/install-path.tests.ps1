# Run with Windows PowerShell -File tools/install-path.tests.ps1 -ScratchDirectory <existing scratch directory>.
param([Parameter(Mandatory)] [string] $ScratchDirectory)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# Load only the PATH update functions, not the installer or its notification.
$installer = Join-Path $PSScriptRoot '../INSTALL.ps1'
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($installer, [ref] $tokens, [ref] $errors)
if ($errors.Count -ne 0) { throw ($errors -join "`n") }
$functions = $ast.FindAll({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
    $node.Name -in @('Add-DirectoryFirst', 'Add-RegistryPathDirectory')
}, $false)
if ($functions.Count -ne 2) { throw 'Expected both installer PATH functions.' }
. ([scriptblock]::Create(($functions.Extent.Text -join "`n")))

Add-Type -Namespace Jecode.InstallTests -Name Registry -MemberDefinition @'
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    public static extern int RegLoadAppKeyW(string file, out Microsoft.Win32.SafeHandles.SafeRegistryHandle hive,
        int access, int options, int reserved);
'@

function Assert-Path {
    param([Microsoft.Win32.RegistryKey] $Key, [string] $Expected, [Microsoft.Win32.RegistryValueKind] $Kind)
    $actual = $Key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    if ($actual -cne $Expected) { throw "Expected raw PATH '$Expected', got '$actual'." }
    if ($Key.GetValueKind('Path') -ne $Kind) { throw "Expected PATH kind $Kind, got $($Key.GetValueKind('Path'))." }
}

$fixture = Join-Path (Resolve-Path -LiteralPath $ScratchDirectory).Path ('jecode-path-' + [Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($fixture) | Out-Null
$handle = $null
$key = $null
try {
    # REG_PROCESS_APPKEY keeps the disposable hive private to this process.
    $result = [Jecode.InstallTests.Registry]::RegLoadAppKeyW((Join-Path $fixture 'env.dat'), [ref] $handle, 0x2001f, 1, 0)
    if ($result -ne 0) { throw [ComponentModel.Win32Exception]::new($result) }
    $key = [Microsoft.Win32.RegistryKey]::FromHandle($handle)
    $directory = Join-Path $env:SystemRoot 'JecodeFixture\bin'
    $string = [Microsoft.Win32.RegistryValueKind]::String
    $expand = [Microsoft.Win32.RegistryValueKind]::ExpandString
    $other = '"C:\Tools";; %SystemRoot%\System32 ;'
    $duplicate = '%SystemRoot%\JecodeFixture\bin\'
    $key.SetValue('Path', "$other$duplicate;", $expand)
    Add-RegistryPathDirectory -Key $key -Directory $directory | Out-Null
    Assert-Path -Key $key -Expected "$directory;$other" -Kind $expand
    Add-RegistryPathDirectory -Key $key -Directory $directory | Out-Null
    Assert-Path -Key $key -Expected "$directory;$other" -Kind $expand

    $key.SetValue('Path', $duplicate, $string)
    Add-RegistryPathDirectory -Key $key -Directory $directory | Out-Null
    Assert-Path -Key $key -Expected "$directory;$duplicate" -Kind $string

    # A semicolon within a quoted directory is not a PATH separator.
    $quoted = '"' + $directory + ';archive"'
    $key.SetValue('Path', "$quoted;$directory", $string)
    Add-RegistryPathDirectory -Key $key -Directory $directory | Out-Null
    Assert-Path -Key $key -Expected "$directory;$quoted" -Kind $string

    $key.DeleteValue('Path')
    Add-RegistryPathDirectory -Key $key -Directory $directory | Out-Null
    Assert-Path -Key $key -Expected $directory -Kind $string
} finally {
    if ($null -ne $key) { $key.Dispose() }
    if ($null -ne $handle) { $handle.Dispose() }
    Remove-Item -LiteralPath $fixture -Recurse -Force
}
'Installer PATH fixture passed.'
