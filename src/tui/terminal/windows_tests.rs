use super::*;
use crate::cancel::Cancellation;
use crate::process;

fn run_console_script(body: &str, timeout: Duration) -> Vec<String> {
    let adapter = crate::native::helper("terminal").unwrap();
    let script = format!(
        "[void][Reflection.Assembly]::LoadFrom('{}')\n{body}",
        adapter.to_string_lossy().replace('\'', "''")
    );
    let output = process::run(
        Command::new("powershell.exe").args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ]),
        None,
        timeout,
        4096,
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(
        output.exit_code,
        Some(0),
        "timed_out={} cancelled={} stdout={} stderr={}",
        output.timed_out,
        output.cancelled,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn native_records_preserve_unicode_and_distinguish_paste_from_shortcuts() {
    let lines = run_console_script(
        r#"
$records = New-Object JecodeConsole+Record[] 4
$record = New-Object JecodeConsole+Record
$record.Type = 1; $record.Down = 1; $record.Key = 65; $record.Character = 97; $records[0] = $record
$record.Down = 0; $records[1] = $record
$record.Key = 18; $record.Character = 55357; $records[2] = $record
$record.Character = 56898; $records[3] = $record
$text = [Text.StringBuilder]::new(); $writer = [IO.StringWriter]::new($text)
$burst = New-Object JecodeConsole+Burst
$burst.Emit($records, 4, $writer, 0); $burst.Flush($writer)
Write-Output ($text.ToString().Trim())
$record.Type = 1; $record.Down = 1; $record.Key = 65; $record.Character = 97; $record.Controls = 0; $records[0] = $record
$record.Key = 66; $record.Character = 98; $records[1] = $record
$record.Key = 13; $record.Character = 13; $records[2] = $record
$null = $text.Clear(); $burst = New-Object JecodeConsole+Burst
$burst.Emit($records, 3, $writer, 0); $burst.Flush($writer)
Write-Output ($text.ToString().Trim())
$record.Key = 9; $record.Character = 9; $record.Controls = 0; $records[0] = $record
$record.Key = 13; $record.Character = 13; $records[1] = $record
$null = $text.Clear(); $burst = New-Object JecodeConsole+Burst
$burst.Emit($records, 2, $writer, 0); $burst.Flush($writer)
Write-Output ($text.ToString().Trim().Replace("`r`n", ';').Replace("`n", ';'))
$record.Key = 50; $record.Character = 64; $record.Controls = 9; $records[0] = $record
$record.Key = 65; $record.Character = 97; $record.Controls = 0; $records[1] = $record
$record.Key = 13; $record.Character = 13; $records[2] = $record
$null = $text.Clear(); $burst = New-Object JecodeConsole+Burst
$burst.Emit($records, 3, $writer, 0); $burst.Flush($writer)
Write-Output ($text.ToString().Trim())
$record.Key = 67; $record.Character = 3; $record.Controls = 8; $records[0] = $record
$record.Key = 13; $record.Character = 13; $record.Controls = 0; $records[1] = $record
$null = $text.Clear(); $burst = New-Object JecodeConsole+Burst
$burst.Emit($records, 2, $writer, 0); $burst.Flush($writer)
Write-Output ($text.ToString().Trim().Replace("`r`n", ';').Replace("`n", ';'))
$record.Type = 2; $record.MouseFlags = 4; $record.MouseButtons = 7864320
Write-Output ([JecodeConsole]::Wheel($record))
$record.MouseButtons = 4287102976
Write-Output ([JecodeConsole]::Wheel($record))
$record.MouseFlags = 0
Write-Output ([JecodeConsole]::Wheel($record))
$record.Type = 1; $record.Down = 1; $record.Key = 65; $record.Character = 97; $record.Controls = 0; $records[0] = $record
$record.Type = 2; $record.MouseFlags = 4; $record.MouseButtons = 7864320; $records[1] = $record
$record.Type = 1; $record.Down = 1; $record.Key = 13; $record.Character = 13; $record.Controls = 0; $records[2] = $record
$null = $text.Clear(); $burst = New-Object JecodeConsole+Burst
$burst.Emit($records, 3, $writer, 0); $burst.Flush($writer)
Write-Output ($text.ToString().Trim())
$wheel = 0; $rows = 0
for ($index = 0; $index -lt 15; $index++) { $rows += [JecodeConsole]::WheelRows([ref]$wheel, 128) }
$fine = @(); $wheel = 0
for ($index = 0; $index -lt 4; $index++) { $fine += [JecodeConsole]::WheelRows([ref]$wheel, 30) }
$wheel = 0; $null = [JecodeConsole]::WheelRows([ref]$wheel, 60)
Write-Output ("$rows " + ($fine -join ',') + " " + [JecodeConsole]::WheelRows([ref]$wheel, -128))
$mixed = @(); $wheel = 0
foreach ($delta in @(90, 120, 30, -90, -120, -30)) { $mixed += [JecodeConsole]::WheelRows([ref]$wheel, $delta) }
Write-Output ($mixed -join ',')
"#,
        Duration::from_secs(10),
    );
    assert_eq!(
        lines,
        [
            "P|97,55357,56898",
            "P|97,98,13",
            "K|9|0|9;K|13|0|13",
            "P|64,97,13",
            "K|67|4|3;K|13|0|13",
            "120",
            "-120",
            "0",
            "K|65|0|97",
            "W|-3",
            "K|13|0|13",
            // ConPTY notches and finer deltas both preserve the wheel remainder.
            "-45 0,0,0,-3 0",
            "0,-3,-3,0,3,3",
        ]
    );
}

#[test]
fn native_control_character_with_matching_letter_key_is_a_shortcut() {
    let lines = run_console_script(
        r#"
function Record([int]$key, [int]$character, [int]$controls) {
    $record = New-Object JecodeConsole+Record
    $record.Type = 1; $record.Down = 1; $record.Repeat = 1
    $record.Key = $key; $record.Character = $character; $record.Controls = $controls
    return $record
}
$writer = [IO.StringWriter]::new()
$burst = New-Object JecodeConsole+Burst
$burst.Emit(@((Record 85 21 0)), 1, $writer, 0)
Write-Output $writer.ToString().Trim()
$writer = [IO.StringWriter]::new()
$burst = New-Object JecodeConsole+Burst
$burst.Emit(@((Record 65 97 0), (Record 66 98 0)), 2, $writer, 0)
$burst.Emit(@((Record 85 21 0)), 1, $writer, 10)
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
$writer = [IO.StringWriter]::new()
$burst = New-Object JecodeConsole+Burst
$burst.Emit(@((Record 85 21 8), (Record 50 64 9), (Record 0 10 0)), 3, $writer, 0)
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
"#,
        Duration::from_secs(10),
    );
    assert_eq!(
        lines,
        ["K|85|4|21", "P|97,98;K|85|4|21", "K|85|4|21;P|64,10"]
    );
}

#[test]
fn native_burst_joins_console_reads_and_keeps_keys_in_order() {
    let lines = run_console_script(
        r#"
function Send([JecodeConsole+Burst]$burst, [IO.StringWriter]$writer, [string]$text, [long]$time) {
    $records = New-Object JecodeConsole+Record[] $text.Length
    for ($index = 0; $index -lt $text.Length; $index++) {
        $record = New-Object JecodeConsole+Record
        $record.Type = 1; $record.Down = 1; $record.Repeat = 1
        $record.Key = if ($text[$index] -eq [char]13) { 13 } else { 0 }
        $record.Character = [uint16][char]$text[$index]
        $records[$index] = $record
    }
    $burst.Emit($records, [uint32]$records.Length, $writer, $time)
}
function PasteText([IO.StringWriter]$writer) {
    $line = $writer.ToString().Trim()
    if (-not $line.StartsWith('P|') -or ($line -split "`n").Length -ne 1) { return 'not one paste' }
    return -join ($line.Substring(2).Split(',') | ForEach-Object { [char][int]$_ })
}
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer '"C:\fixture\' 0
Write-Output ($writer.ToString().Length -eq 0)
Send $burst $writer 'beta.txt"' 10
Write-Output ($writer.ToString().Length -eq 0)
$burst.Idle($writer, 61)
Write-Output ((PasteText $writer) -eq '"C:\fixture\beta.txt"')
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer 'a' 0
Write-Output ($writer.ToString().Trim() -eq 'K|0|0|97')
Send $burst $writer "`r" 10
$burst.Idle($writer, 61)
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer "a`r" 0
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer "a`r`n" 0
Send $burst $writer "b`r" 10
$burst.Idle($writer, 61)
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer 'first' 0
Send $burst $writer "`r`nsecond" 10
$burst.Idle($writer, 61)
Write-Output ((PasteText $writer) -eq "first`r`nsecond")
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer 'ab' 0
Write-Output ($writer.ToString().Length -eq 0)
$shortcut = New-Object JecodeConsole+Record
$shortcut.Type = 1; $shortcut.Down = 1; $shortcut.Key = 81
$shortcut.Character = 17; $shortcut.Controls = 8
$wheel = New-Object JecodeConsole+Record
$wheel.Type = 2; $wheel.MouseFlags = 4; $wheel.MouseButtons = 7864320
$burst.Emit(@($shortcut, $wheel), 2, $writer, 10)
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
$large = New-Object JecodeConsole+Record[] 17
for ($index = 0; $index -lt $large.Length; $index++) {
    $record = New-Object JecodeConsole+Record
    $record.Type = 1; $record.Down = 1; $record.Repeat = 65535
    $record.Key = 88; $record.Character = 120
    $large[$index] = $record
}
$burst.Emit($large, [uint32]$large.Length, $writer, 0)
$burst.Idle($writer, 60)
Send $burst $writer 'a' 70
$burst.Idle($writer, 130)
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
$record = $large[16]; $record.Repeat = 17; $large[16] = $record
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
$burst.Emit($large, [uint32]$large.Length, $writer, 0)
$burst.Idle($writer, 60)
Write-Output $writer.ToString().Trim()
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
$first = New-Object JecodeConsole+Record[] 8
$second = New-Object JecodeConsole+Record[] 9
[array]::Copy($large, 0, $first, 0, 8)
[array]::Copy($large, 8, $second, 0, 9)
$record = $large[16]; $record.Repeat = 65535; $second[8] = $record
$burst.Emit($first, 8, $writer, 0)
Write-Output ($writer.ToString().Length -eq 0)
$burst.Emit($second, 9, $writer, 10)
Write-Output ($writer.ToString().Length -eq 0)
$burst.Idle($writer, 61)
Write-Output $writer.ToString().Trim()
"#,
        Duration::from_secs(10),
    );
    assert_eq!(
        lines,
        [
            "True",
            "True",
            "True",
            "True",
            "K|0|0|97;K|13|0|13",
            "K|0|0|97;K|13|0|13",
            "P|97,13,10;P|98,13",
            "True",
            "True",
            "P|97,98;K|81|4|17;W|-3",
            "I|overflow;K|0|0|97",
            "I|overflow",
            "True",
            "True",
            "I|overflow",
        ]
    );
}

#[test]
fn native_alt_numpad_character_keeps_pasted_path_atomic() {
    let lines = run_console_script(
        r#"
function Record([int]$down, [int]$key, [int]$character, [int]$controls) {
    $record = New-Object JecodeConsole+Record
    $record.Type = 1; $record.Down = $down; $record.Repeat = 1
    $record.Key = $key; $record.Character = $character; $record.Controls = $controls
    return $record
}
$records = New-Object JecodeConsole+Record[] 8
$records[0] = Record 1 65 97 0
$records[1] = Record 1 18 0 2
$records[2] = Record 1 105 0 2
$records[3] = Record 0 105 0 2
$records[4] = Record 1 102 0 2
$records[5] = Record 0 102 0 2
$records[6] = Record 0 18 96 0
$records[7] = Record 1 66 98 0
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
$burst.Emit($records, [uint32]$records.Length, $writer, 0)
$burst.Idle($writer, 60)
Write-Output $writer.ToString().Trim()
$other = @( (Record 1 70 0 2), (Record 1 105 0 0) )
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
$burst.Emit($other, [uint32]$other.Length, $writer, 0)
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
"#,
        Duration::from_secs(10),
    );
    assert_eq!(lines, ["P|97,96,98", "K|70|1|0;K|105|0|0"]);
}

#[test]
fn native_typing_arrives_on_each_read_and_bulk_continues_across_reads() {
    let lines = run_console_script(
        r#"
function Send([JecodeConsole+Burst]$burst, [IO.StringWriter]$writer, [string]$text, [long]$time) {
    $records = New-Object JecodeConsole+Record[] $text.Length
    for ($index = 0; $index -lt $text.Length; $index++) {
        $record = New-Object JecodeConsole+Record
        $record.Type = 1; $record.Down = 1; $record.Repeat = 1
        $record.Key = if ($text[$index] -eq [char]13) { 13 } else { 0 }
        $record.Character = [uint16][char]$text[$index]
        $records[$index] = $record
    }
    $burst.Emit($records, [uint32]$records.Length, $writer, $time)
}
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
for ($index = 0; $index -lt 10; $index++) {
    Send $burst $writer 'a' ($index * 30)
    $lines = @($writer.ToString().Trim() -split "`n")
    if ($lines.Length -ne $index + 1 -or $lines[-1].Trim() -ne 'K|0|0|97') { throw 'typed key delayed' }
}
Send $burst $writer "`r" 300
Write-Output (($writer.ToString().Trim() -split "`n")[-1].Trim() -eq 'K|13|0|13')
$smile = [char]::ConvertFromUtf32(128578)
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer $smile 0
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer ($smile + "`r") 0
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer 'first' 0
Send $burst $writer "`r" 10
Send $burst $writer "`nsecond" 20
$burst.Idle($writer, 71)
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer ([string][char]27) 0
Send $burst $writer '[200~' 10
Send $burst $writer "hi`r`n" 20
Send $burst $writer ([char]::ConvertFromUtf32(128578)) 30
Send $burst $writer ([string][char]27) 40
Send $burst $writer '[20' 50
Send $burst $writer '1~' 60
Send $burst $writer "`r" 70
Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
"#,
        Duration::from_secs(10),
    );
    assert_eq!(
        lines,
        [
            "True",
            "K|0|0|55357;K|0|0|56898",
            "K|0|0|55357;K|0|0|56898;K|13|0|13",
            "P|102,105,114,115,116,13,10,115,101,99,111,110,100",
            "K|0|0|27;P|91,50,48,48,126,104,105,13,10,55357,56898,27,91,50,48,49,126;K|13|0|13",
        ]
    );
}

#[test]
fn native_slow_file_drop_and_split_overflow_remain_atomic() {
    let lines = run_console_script(
        r#"
function Send([JecodeConsole+Burst]$burst, [IO.StringWriter]$writer, [string]$text, [long]$time) {
    $records = New-Object JecodeConsole+Record[] $text.Length
    for ($index = 0; $index -lt $text.Length; $index++) {
        $record = New-Object JecodeConsole+Record
        $record.Type = 1; $record.Down = 1; $record.Repeat = 1
        $record.Character = [uint16][char]$text[$index]
        $records[$index] = $record
    }
    $burst.Emit($records, [uint32]$records.Length, $writer, $time)
}
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
Send $burst $writer '"C:\fixture\' 0
$burst.Idle($writer, 5)
Write-Output ($writer.ToString().Length -eq 0)
Send $burst $writer 'beta.txt"' 10
$burst.Idle($writer, 60)
Write-Output ($writer.ToString().Length -eq 0)
$burst.Idle($writer, 61)
$lines = @($writer.ToString().Trim() -split "`n")
Write-Output ($lines.Length -eq 1 -and $lines[0].StartsWith('P|'))
$path = -join ($lines[0].Substring(2).Split(',') | ForEach-Object { [char][int]$_ })
Write-Output ($path -eq '"C:\fixture\beta.txt"')

$record = New-Object JecodeConsole+Record
$record.Type = 1; $record.Down = 1; $record.Repeat = 65535
$record.Key = 88; $record.Character = 120
$first = New-Object JecodeConsole+Record[] 8
for ($index = 0; $index -lt 8; $index++) { $first[$index] = $record }
$second = New-Object JecodeConsole+Record[] 9
[array]::Copy($first, $second, 8)
$record.Repeat = 18; $second[8] = $record
$burst = New-Object JecodeConsole+Burst
$writer = [IO.StringWriter]::new()
$burst.Emit($first, 8, $writer, 0)
$burst.Idle($writer, 5)
Write-Output ($writer.ToString().Length -eq 0)
$burst.Emit($second, 9, $writer, 10)
$burst.Idle($writer, 61)
Write-Output ($writer.ToString().Trim() -eq 'I|overflow')
"#,
        Duration::from_secs(20),
    );
    assert_eq!(lines, ["True", "True", "True", "True", "True", "True"]);
}

#[test]
fn native_burst_preserves_backspace_tab_esc_and_following_enter() {
    let lines = run_console_script(
        r#"
function Record([int]$key, [int]$character) {
    $record = New-Object JecodeConsole+Record
    $record.Type = 1; $record.Down = 1; $record.Repeat = 1
    $record.Key = $key; $record.Character = $character
    return $record
}
foreach ($pair in @(@(8,8), @(9,9), @(27,27))) {
    $burst = New-Object JecodeConsole+Burst
    $writer = [IO.StringWriter]::new()
    $burst.Emit(@((Record 65 97), (Record $pair[0] $pair[1])), 2, $writer, 0)
    $burst.Emit(@((Record 13 13)), 1, $writer, 10)
    Write-Output ($writer.ToString().Trim() -replace "`r", '' -replace "`n", ';')
}
"#,
        Duration::from_secs(10),
    );
    assert_eq!(
        lines,
        [
            "K|65|0|97;K|8|0|8;K|13|0|13",
            "K|65|0|97;K|9|0|9;K|13|0|13",
            "K|65|0|97;K|27|0|27;K|13|0|13",
        ]
    );
}

#[test]
fn decodes_native_modifiers_and_unicode_paste() {
    assert!(matches!(parse("I|overflow"), Input::PasteOverflow));
    assert!(matches!(parse("W|-3"), Input::Scroll(-3)));
    assert!(matches!(parse("W|3"), Input::Scroll(3)));
    assert!(matches!(parse("W|invalid"), Input::Error(_)));
    assert!(
        matches!(parse("R|503|7|437|80,111,119,101,114,83,104,101,108,108,32,946,55357,56898"), Input::Modes(503, 7, 437, title) if title == "80,111,119,101,114,83,104,101,108,108,32,946,55357,56898")
    );
    assert!(matches!(parse("R|503|7|437|-"), Input::Modes(503, 7, 437, title) if title == "-"));
    assert!(matches!(parse("R|503|7|437|"), Input::Modes(503, 7, 437, title) if title.is_empty()));
    for invalid in ["R|503|7|437", "R|503|7|437|65536", "R|503|7|437|1,,2"] {
        assert!(matches!(parse(invalid), Input::Error(_)), "{invalid}");
    }
    assert!(matches!(parse("K|13|2|13"), Input::Key(key) if key.shift() && !key.ctrl()));
    assert!(matches!(parse("K|67|4|3"), Input::Key(key) if key.ctrl() && !key.shift()));
    assert!(
        matches!(parse("P|55357,56898,9,13,10"), Input::Paste(units) if units == [55357, 56898, 9, 13, 10])
    );
    assert!(matches!(
        parse("S|32|12"),
        Input::Size(Geometry {
            width: 32,
            height: 12
        })
    ));
    assert!(matches!(parse("S|0|12"), Input::Error(_)));
    assert!(matches!(parse("S|32"), Input::Error(_)));
    assert!(matches!(parse("S|32|bad"), Input::Error(_)));
}
