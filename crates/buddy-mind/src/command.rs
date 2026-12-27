//! The command line: PowerShell, run as the person, the way a
//! skilled person uses a terminal. Before a command runs, PowerShell's own
//! parser says what it is made of (commands, the programs they resolve to,
//! file redirections, .NET member calls, code built at run time). For
//! commands that support it, PowerShell's own `-WhatIf` says exactly what
//! would change. Nothing here keeps a list of commands.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::Engine as _;
use buddy_win::halt::Mark;
use serde::Deserialize;

/// What PowerShell's parser and command lookup say about a command line.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct CommandFacts {
    /// Parse errors: a command that doesn't parse never runs.
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub commands: Vec<CommandInfo>,
    /// Output redirected to a file (`>`, `>>`): it writes.
    #[serde(default)]
    pub redirects: bool,
    /// .NET member calls (`[IO.File]::Delete(..)`, `$f.Delete()`), except
    /// the static ones of .NET's plain value types (`[math]::Round(..)`),
    /// which only calculate.
    #[serde(default)]
    pub members: bool,
    /// A command whose name is only known at run time (`& $x`, `& { }`).
    #[serde(default)]
    pub dynamic: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct CommandInfo {
    /// As written.
    pub name: String,
    /// "cmdlet", "function", "application", "externalscript", ... or
    /// "unknown" when PowerShell finds no such command.
    pub kind: String,
    /// What it resolves to (an alias to its command, a program to its file).
    pub resolved: String,
    /// The cmdlet's verb (Get, Remove, Send, ...), empty for programs.
    pub verb: String,
    /// PowerShell's own group for that verb (Get-Verb): Common, Data,
    /// Lifecycle, Diagnostic, Communications, Security, Other.
    #[serde(default)]
    pub group: String,
    /// It supports -WhatIf.
    pub whatif: bool,
    /// It only passes objects along the pipeline (sorts, filters, picks), as
    /// its own parameters show: Windows' own `*-Object` command that takes
    /// piped objects, names no file, and isn't told to call a method.
    #[serde(default)]
    pub passes: bool,
}

/// What running a command gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    pub exit: i32,
    /// Standard output and errors, as text.
    pub output: String,
    pub timed_out: bool,
}

/// The parse and lookup, done by PowerShell itself. The command comes in an
/// environment variable, so no quoting can change it; nothing in it runs.
const FACTS: &str = r#"
$known = @(Get-Variable | ForEach-Object { $_.Name })
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$cmd = $env:BUDDY_CMD
$errs = $null; $tokens = $null
$ast = [System.Management.Automation.Language.Parser]::ParseInput($cmd, [ref]$tokens, [ref]$errs)
$out = [ordered]@{ errors = @($errs | ForEach-Object { $p = $_.Extent.StartScriptPosition; $l = "$($p.Line)"; $at = [math]::Max(0, $p.ColumnNumber - 40); "$($_.Message) Near: $($l.Substring([math]::Min($at, $l.Length), [math]::Min(70, $l.Length - [math]::Min($at, $l.Length))))" }); commands = @(); redirects = $false; members = $false; dynamic = $false }
foreach ($c in $ast.FindAll({ $args[0] -is [System.Management.Automation.Language.CommandAst] }, $true)) {
  $name = $c.GetCommandName()
  if (-not $name) { $out.dynamic = $true; continue }
  $info = [ordered]@{ name = $name; kind = 'unknown'; resolved = $name; verb = ''; group = ''; whatif = $false; passes = $false }
  $gc = Get-Command $name -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($gc -and $gc.CommandType -eq 'Alias') { $gc = Get-Command $gc.Definition -ErrorAction SilentlyContinue | Select-Object -First 1 }
  if ($gc) {
    $info.kind = "$($gc.CommandType)".ToLower(); $info.resolved = $gc.Name
    if ($gc.Verb) { $info.verb = $gc.Verb; $v = Get-Verb $gc.Verb; if ($v) { $info.group = "$($v.Group)" } }
    $p = $gc.Parameters
    if ($p -and $p.ContainsKey('WhatIf')) { $info.whatif = $true }
    if ($p -and $gc.CommandType -eq 'Cmdlet' -and $gc.Noun -eq 'Object' -and "$($gc.ModuleName)" -match '^Microsoft\.PowerShell\.(Core|Utility)$' -and $p.ContainsKey('InputObject') -and -not ($p.Keys -match 'Path')) {
      $args1 = @($c.CommandElements | Select-Object -Skip 1)
      $blocks = @($args1 | Where-Object { -not ($_ -is [System.Management.Automation.Language.CommandParameterAst] -and -not $_.Argument) -and $_ -isnot [System.Management.Automation.Language.ScriptBlockExpressionAst] })
      $info.passes = (-not $p.ContainsKey('MemberName')) -or ($blocks.Count -eq 0)
    }
    if ($gc.CommandType -eq 'Cmdlet' -and $gc.Verb -eq 'Write' -and "$($gc.ModuleName)" -eq 'Microsoft.PowerShell.Utility') { $info.passes = $true }
  }
  $out.commands += $info
}
foreach ($r in $ast.FindAll({ $args[0] -is [System.Management.Automation.Language.FileRedirectionAst] }, $true)) {
  $to = $r.Location
  if ($to -is [System.Management.Automation.Language.VariableExpressionAst] -and $to.VariablePath.UserPath -eq 'null') { continue }
  $out.redirects = $true
  if ($to -is [System.Management.Automation.Language.StringConstantExpressionAst] -and -not [IO.Path]::IsPathRooted($to.Value)) { $out.errors += "'$($to.Value)' is not a full path: give the file's whole path" }
}
$set = @($ast.FindAll({ $args[0] -is [System.Management.Automation.Language.AssignmentStatementAst] }, $true) | ForEach-Object { $_.Left.FindAll({ $args[0] -is [System.Management.Automation.Language.VariableExpressionAst] }, $true) } | ForEach-Object { $_.VariablePath.UserPath })
$set += @($ast.FindAll({ $args[0] -is [System.Management.Automation.Language.ForEachStatementAst] }, $true) | ForEach-Object { $_.Variable.VariablePath.UserPath })
$set += @($ast.FindAll({ $args[0] -is [System.Management.Automation.Language.ParameterAst] }, $true) | ForEach-Object { $_.Name.VariablePath.UserPath })
$set = @($set | ForEach-Object { $_ -replace '^(script|global|local|private):', '' })
$auto = @('_', 'PSItem', 'args', 'input', 'this', 'Matches', 'LASTEXITCODE', 'foreach', 'switch', 'Error', 'StackTrace', 'PSCmdlet', 'MyInvocation', 'PSBoundParameters', 'Event', 'Sender', 'OFS')
$named = @($ast.FindAll({ $args[0] -is [System.Management.Automation.Language.CommandParameterAst] -and $args[0].ParameterName -match 'Variable$' }, $true)).Count -or ($out.commands | Where-Object { $_.resolved -match '-Variable$' })
if (-not $named) {
  $unset = @($ast.FindAll({ $args[0] -is [System.Management.Automation.Language.VariableExpressionAst] }, $true) | Where-Object { -not $_.VariablePath.IsDriveQualified } | ForEach-Object { $_.VariablePath.UserPath -replace '^(script|global|local|private):', '' } | Select-Object -Unique | Where-Object { $known -notcontains $_ -and $set -notcontains $_ -and $auto -notcontains $_ })
  foreach ($n in $unset) { $out.errors += "`$$n was never given a value, so it is empty; for text that has a dollar sign in it, use single quotes" }
}
$text = @('Trim', 'TrimStart', 'TrimEnd', 'Split', 'Substring', 'ToString', 'ToUpper', 'ToLower', 'PadLeft', 'PadRight', 'StartsWith', 'EndsWith', 'Contains', 'ContainsKey', 'IndexOf', 'LastIndexOf', 'Match', 'Matches', 'IsMatch', 'AddDays', 'AddMonths', 'GetEnumerator')
$pure = @('math', 'string', 'datetime', 'timespan', 'regex', 'convert', 'int', 'long', 'double', 'decimal', 'char', 'version', 'guid')
foreach ($m in $ast.FindAll({ $args[0] -is [System.Management.Automation.Language.InvokeMemberExpressionAst] }, $true)) {
  $on = $m.Expression
  $calc = $m.Static -and $on -is [System.Management.Automation.Language.TypeExpressionAst] -and ($pure -contains ($on.TypeName.FullName -replace '^System\.', ''))
  $does = if ($m.Member -is [System.Management.Automation.Language.StringConstantExpressionAst]) { $m.Member.Value } else { '' }
  if (-not $m.Static -and $text -contains $does) { $calc = $true }
  if (-not $calc) { $out.members = $true }
}
$out | ConvertTo-Json -Depth 4 -Compress
"#;

/// Most output kept from a command.
const OUTPUT_CHARS: usize = 6000;

fn encoded(script: &str) -> String {
    let wide: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(wide)
}

/// The name of the folder commands run in.
const WORK_FOLDER: &str = "buddy-commands-run-here";

/// An empty folder of Buddy's own for commands to run in. A file named
/// without its folder then never means one of the person's (seen live: a
/// bare "letter.txt" landed in their home folder).
fn work_folder() -> Result<std::path::PathBuf, String> {
    let dir = std::env::temp_dir().join(WORK_FOLDER);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("no folder for commands to run in ({}): {e}", dir.display()))?;
    Ok(dir)
}

/// Runs a PowerShell script in Buddy's own empty folder, with a time limit:
/// past it, or at a stop, the process and everything it started are ended.
fn powershell(
    script: &str,
    cmd: Option<&str>,
    limit: Duration,
    halt: Option<Mark>,
) -> Result<Ran, String> {
    // Progress records would come back as serialized objects on the error
    // stream (`#< CLIXML ...`): noise that hides the real output.
    let script = format!("$ProgressPreference = 'SilentlyContinue'\n{script}");
    let script = script.as_str();
    let mut c = Command::new("powershell.exe");
    c.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        &encoded(script),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    c.current_dir(work_folder()?);
    if let Some(cmd) = cmd {
        c.env("BUDDY_CMD", cmd);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = c
        .spawn()
        .map_err(|e| format!("PowerShell didn't start: {e}"))?;
    let pid = child.id();
    // The output is read as it comes. A program the command started (an
    // editor, a browser) holds the same pipes and may outlive PowerShell, so
    // the end of the output is waited for only briefly once PowerShell ends.
    let out = drain(child.stdout.take().expect("piped"));
    let err = drain(child.stderr.take().expect("piped"));
    let started = std::time::Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if started.elapsed() >= limit || halt.is_some_and(|h| h.stopped()) => {
                timed_out = true;
                // The whole tree: a command may have started others.
                let _ = Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                break child.wait().ok();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(e) => return Err(format!("waiting for PowerShell: {e}")),
        }
    };
    let until = std::time::Instant::now() + Duration::from_millis(1500);
    let mut text = String::from_utf8_lossy(&out.take(until)).into_owned();
    let errors = plain_errors(&String::from_utf8_lossy(&err.take(until)));
    if !errors.trim().is_empty() {
        text.push_str(&errors);
    }
    if text.chars().count() > OUTPUT_CHARS {
        text = format!(
            "{}\n… (output cut at {OUTPUT_CHARS} characters)",
            text.chars().take(OUTPUT_CHARS).collect::<String>()
        );
    }
    Ok(Ran {
        exit: status.and_then(|s| s.code()).unwrap_or(-1),
        output: text,
        timed_out,
    })
}

/// The error stream as text. Redirected, PowerShell may write it as
/// serialized records (`#< CLIXML`): their error lines are kept, progress
/// records and markup dropped.
fn plain_errors(s: &str) -> String {
    let Some(xml) = s.trim_start().strip_prefix("#< CLIXML") else {
        return s.to_owned();
    };
    let mut out = String::new();
    for part in xml.split("<S S=\"Error\">").skip(1) {
        let text = part.split("</S>").next().unwrap_or("");
        out.push_str(
            &text
                .replace("_x000D__x000A_", "\n")
                .replace("_x000A_", "\n")
                .replace("_x000D_", "")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&"),
        );
    }
    out
}

/// A pipe read on its own thread into a buffer.
struct Drained {
    buf: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    ended: std::sync::mpsc::Receiver<()>,
}

fn drain(mut pipe: impl Read + Send + 'static) -> Drained {
    let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (tx, ended) = std::sync::mpsc::channel();
    let b = buf.clone();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            b.lock()
                .unwrap_or_else(|p| p.into_inner())
                .extend_from_slice(&chunk[..n]);
        }
        let _ = tx.send(());
    });
    Drained { buf, ended }
}

impl Drained {
    /// What was read, once the pipe ends or the time is up (the reader is
    /// left to finish when the program holding the pipe ends).
    fn take(&self, until: std::time::Instant) -> Vec<u8> {
        let left = until.saturating_duration_since(std::time::Instant::now());
        let _ = self.ended.recv_timeout(left);
        self.buf.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// What the command is made of, from PowerShell's parser (runs nothing).
pub fn facts(cmd: &str) -> Result<CommandFacts, String> {
    let r = powershell(FACTS, Some(cmd), Duration::from_secs(20), None)?;
    let json = r
        .output
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'));
    let json = json.ok_or_else(|| format!("PowerShell gave no analysis: {}", r.output.trim()))?;
    serde_json::from_str(json).map_err(|e| format!("PowerShell's analysis didn't read: {e}"))
}

/// What the command would change, from PowerShell's own -WhatIf, for
/// commands that all support it (the caller checks): nothing changes.
pub fn preview(cmd: &str) -> Result<Vec<String>, String> {
    let script = format!(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8\n$WhatIfPreference = $true\n{cmd}"
    );
    let r = powershell(&script, None, Duration::from_secs(30), None)?;
    Ok(r.output
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("What if:")
                .map(|w| w.trim().to_owned())
        })
        .collect())
}

/// Runs the command, as the person. It ends at its first error: what comes
/// after one was written for the case that it worked.
pub fn run(cmd: &str, limit: Duration, halt: Mark) -> Result<Ran, String> {
    let script = format!(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8\n$ErrorActionPreference = 'Stop'\n{cmd}\n\
         if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}; exit 0"
    );
    powershell(&script, None, limit, Some(halt))
}

/// One file operation a preview announces: PowerShell's own name for it
/// ("Rename File"), the item it acts on, and where the result goes.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    pub operation: String,
    pub item: Option<String>,
    pub destination: Option<String>,
}

/// The operations in a preview's "What if:" lines; a line that doesn't
/// read as one gives an operation with neither item nor destination.
pub fn effects(preview: &[String]) -> Vec<Effect> {
    preview
        .iter()
        .map(|l| {
            let operation = l
                .split_once("operation \"")
                .and_then(|(_, r)| r.split_once('"'))
                .map(|(o, _)| o.to_owned())
                .unwrap_or_default();
            let target = l
                .split_once("on target \"")
                .map(|(_, r)| r.rsplit_once('"').map(|(t, _)| t).unwrap_or(r))
                .unwrap_or("");
            let (item, destination) = match target.split_once("Destination: ") {
                Some((i, d)) => (
                    i.trim().strip_prefix("Item: ").map(|i| i.trim().to_owned()),
                    Some(d.trim().to_owned()),
                ),
                None => (None, None),
            };
            Effect {
                operation,
                item: item.filter(|i| !i.is_empty()),
                destination: destination.filter(|d| !d.is_empty()),
            }
        })
        .collect()
}

/// How sure the parser is of what a command does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// It only reads and calculates.
    Reads,
    /// It also writes, and PowerShell can say beforehand what.
    Writes,
    /// A program, or code that nobody can weigh beforehand.
    Unsure,
}

pub fn weigh(f: &CommandFacts) -> Weight {
    const READS: [&str; 12] = [
        "Get",
        "Test",
        "Measure",
        "Select",
        "Find",
        "Resolve",
        "Compare",
        "ConvertTo",
        "ConvertFrom",
        "Format",
        "Join",
        "Split",
    ];
    const WRITES: [&str; 6] = ["New", "Set", "Add", "Out", "Export", "Copy"];
    if f.members || f.dynamic || f.redirects {
        return Weight::Unsure;
    }
    let mut weight = Weight::Reads;
    for c in &f.commands {
        let built_in = c.kind == "cmdlet" || c.kind == "function";
        let reads = c.passes
            || READS.contains(&c.verb.as_str())
            || matches!(
                c.resolved.as_str(),
                "Import-Csv" | "Out-String" | "Out-Null"
            );
        if built_in && reads {
            continue;
        }
        if built_in && c.whatif && WRITES.contains(&c.verb.as_str()) {
            weight = Weight::Writes;
        } else {
            return Weight::Unsure;
        }
    }
    weight
}

/// Whether a preview only makes files that aren't there yet, or writes ones
/// in `own` (made by Buddy itself).
pub fn only_adds(preview: &[String], own: &[String]) -> bool {
    !preview.is_empty()
        && preview.iter().all(|l| {
            let target = l
                .split_once("on target \"")
                .and_then(|(_, r)| r.rsplit_once('"'))
                .map_or("", |(t, _)| t);
            let to = target
                .split_once("Destination: ")
                .map_or(target, |(_, d)| d)
                .trim();
            let to = to.strip_prefix("Path: ").unwrap_or(to);
            let path = std::path::Path::new(to);
            path.is_absolute() && (!path.exists() || own.iter().any(|o| o.eq_ignore_ascii_case(to)))
        })
}

/// The files a preview says will be written.
pub fn written(preview: &[String]) -> Vec<String> {
    effects(preview)
        .into_iter()
        .zip(preview)
        .filter_map(|(e, l)| {
            e.destination.or_else(|| {
                let (t, _) = l.split_once("on target \"")?.1.rsplit_once('"')?;
                Some(t.strip_prefix("Path: ").unwrap_or(t).to_owned())
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_command_does_is_known_before_it_runs() {
        for (cmd, weight) in [
            (
                "Get-ChildItem C:\\Windows | Sort-Object Length",
                Weight::Reads,
            ),
            ("Import-Csv C:\\a.csv | Group-Object Shop", Weight::Reads),
            (
                "Set-Content -Path C:\\none\\a.txt -Value hi",
                Weight::Writes,
            ),
            ("(Get-Content C:\\a.txt).Trim().Split(' ')", Weight::Reads),
            ("(Get-Item C:\\a.txt).MoveTo('C:\\b.txt')", Weight::Unsure),
            (
                "(Get-Item C:\\a.txt).Replace('C:\\b', 'C:\\c')",
                Weight::Unsure,
            ),
            ("Remove-Item C:\\none\\a.txt", Weight::Unsure),
            ("[IO.File]::Delete('C:\\none\\a.txt')", Weight::Unsure),
            ("Get-Date > C:\\none\\a.txt", Weight::Unsure),
            ("cmd /c del C:\\none\\a.txt", Weight::Unsure),
            ("Start-Process notepad", Weight::Unsure),
        ] {
            let f = facts(cmd).unwrap();
            assert!(f.errors.is_empty(), "{cmd}: {:?}", f.errors);
            assert_eq!(weigh(&f), weight, "{cmd}");
        }
    }

    #[test]
    fn writing_over_a_file_is_not_adding_one() {
        let line = |t: &str| {
            vec![format!(
                "Performing the operation \"Set Content\" on target \"Path: {t}\"."
            )]
        };
        let there = std::env::current_exe().unwrap();
        let there = there.to_string_lossy().into_owned();
        assert!(only_adds(&line("C:\\none\\new.txt"), &[]));
        assert!(!only_adds(&line(&there), &[]));
        assert!(only_adds(&line(&there), std::slice::from_ref(&there)));
        assert!(!only_adds(&[], &[]), "nothing said is nothing known");
    }
}
