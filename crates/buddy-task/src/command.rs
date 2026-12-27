//! The command line (PLAN.md §7.2): PowerShell, run as the person, the way a
//! skilled person uses a terminal. Before a command runs, PowerShell's own
//! parser says what it is made of (commands, the programs they resolve to,
//! file redirections, .NET member calls, code built at run time). For
//! commands that support it, PowerShell's own `-WhatIf` says exactly what
//! would change. Nothing here keeps a list of commands.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::Engine as _;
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
$out = [ordered]@{ errors = @($errs | ForEach-Object { $_.Message }); commands = @(); redirects = $false; members = $false; dynamic = $false }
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
$pure = @('math', 'string', 'datetime', 'timespan', 'regex', 'convert', 'int', 'long', 'double', 'decimal', 'char', 'version', 'guid')
foreach ($m in $ast.FindAll({ $args[0] -is [System.Management.Automation.Language.InvokeMemberExpressionAst] }, $true)) {
  $on = $m.Expression
  $calc = $m.Static -and $on -is [System.Management.Automation.Language.TypeExpressionAst] -and ($pure -contains ($on.TypeName.FullName -replace '^System\.', ''))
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

/// Whether a preview acts in the folder commands run in: a file was named
/// without its folder.
pub fn names_no_folder(preview: &[String]) -> bool {
    let inside = format!("\\{WORK_FOLDER}");
    preview.iter().any(|l| l.contains(&inside))
}

/// Runs a PowerShell script in Buddy's own empty folder, with a time limit:
/// past it, the process and everything it started are ended.
fn powershell(script: &str, cmd: Option<&str>, limit: Duration) -> Result<Ran, String> {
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
            Ok(None) if started.elapsed() >= limit => {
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
    let r = powershell(FACTS, Some(cmd), Duration::from_secs(20))?;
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
    let r = powershell(&script, None, Duration::from_secs(30))?;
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
pub fn run(cmd: &str, limit: Duration) -> Result<Ran, String> {
    let script = format!(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8\n$ErrorActionPreference = 'Stop'\n{cmd}"
    );
    powershell(&script, None, limit)
}

/// Runs a command that only reads. An error (a folder that may not be
/// opened) doesn't end it: the rest is still worth reading.
pub fn read(cmd: &str, limit: Duration) -> Result<Ran, String> {
    let script = format!("[Console]::OutputEncoding = [Text.Encoding]::UTF8\n{cmd}");
    powershell(&script, None, limit)
}

/// The targets a preview names: `... on target "C:\x.txt"` (some say
/// `"Path: C:\x.txt"`).
pub fn targets(preview: &[String]) -> Vec<String> {
    preview
        .iter()
        .filter_map(|l| {
            let (_, rest) = l.split_once("on target \"")?;
            let t = rest.rsplit_once('"').map(|(t, _)| t).unwrap_or(rest);
            let t = t.strip_prefix("Path: ").unwrap_or(t);
            Some(t.trim().to_owned())
        })
        .filter(|t| !t.is_empty())
        .collect()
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

/// Moves `from` back to `to` (an undo); never over something already there.
pub fn move_path(from: &str, to: &str) -> Result<(), String> {
    let to_path = std::path::Path::new(to);
    if to_path.exists() {
        return Err(format!("{to} is there again; {from} left where it is"));
    }
    if let Some(parent) = to_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::rename(from, to).map_err(|e| format!("couldn't move {from} back to {to}: {e}"))
}

/// Moves what a task created into `dir`, out of the person's way: an undo
/// that deletes nothing.
pub fn put_away(path: &str, dir: &std::path::Path) -> Result<String, String> {
    let src = std::path::Path::new(path);
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{path} has no name"))?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = dir.join(name);
    std::fs::rename(src, &to)
        .map(|_| to.to_string_lossy().into_owned())
        .map_err(|e| format!("couldn't put away {path}: {e}"))
}

/// Copies files that are about to change into `dir`, so they can be put
/// back (§6.3). Folders and missing paths are skipped. Returns (original,
/// copy) pairs.
pub fn set_aside(paths: &[String], dir: &std::path::Path) -> Vec<(String, String)> {
    let mut kept = Vec::new();
    if std::fs::create_dir_all(dir).is_err() {
        return kept;
    }
    for (i, p) in paths.iter().enumerate() {
        let src = std::path::Path::new(p);
        if !src.is_file() {
            continue;
        }
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        let copy = dir.join(format!("{i}-{name}"));
        if std::fs::copy(src, &copy).is_ok() {
            kept.push((p.clone(), copy.to_string_lossy().into_owned()));
        }
    }
    kept
}

/// Puts a set-aside copy back where it was.
pub fn restore(copy: &str, original: &str) -> Result<(), String> {
    if let Some(parent) = std::path::Path::new(original).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::copy(copy, original)
        .map(|_| ())
        .map_err(|e| format!("couldn't put back {original}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_starts_a_lasting_program_still_returns() {
        // A program started by the command holds PowerShell's pipes and
        // outlives it (as an editor would); no window is opened here.
        let started = std::time::Instant::now();
        let r = run(
            "$i = New-Object System.Diagnostics.ProcessStartInfo 'ping.exe', '-n 25 127.0.0.1'; $i.UseShellExecute = $false; $i.CreateNoWindow = $true; $p = [System.Diagnostics.Process]::Start($i); \"started $($p.Id)\"",
            Duration::from_secs(60),
        )
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "{:?}",
            started.elapsed()
        );
        assert!(r.output.contains("started"), "{}", r.output);
        assert!(!r.timed_out);
        if let Some(pid) = r.output.split_whitespace().nth(1) {
            let _ = Command::new("taskkill").args(["/PID", pid, "/F"]).output();
        }
    }

    #[test]
    fn a_previews_file_operations_are_read_and_undone_by_moving() {
        let dir = std::env::temp_dir().join(format!("buddy-effects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        let d = dir.display();
        let lines = preview(&format!(
            "Rename-Item '{d}\\a.txt' a2.txt; New-Item -ItemType Directory '{d}\\Reports'; Copy-Item '{d}\\a.txt' '{d}\\sub'; Remove-Item '{d}\\a.txt'"
        ))
        .unwrap();
        let e = effects(&lines);
        assert_eq!(e.len(), 4, "{lines:?}");
        assert_eq!(e[0].operation, "Rename File");
        assert_eq!(e[0].item.as_deref(), Some(format!("{d}\\a.txt").as_str()));
        assert_eq!(
            e[0].destination.as_deref(),
            Some(format!("{d}\\a2.txt").as_str())
        );
        assert_eq!(
            (e[1].operation.as_str(), e[1].item.as_deref()),
            ("Create Directory", None)
        );
        assert_eq!(
            e[2].destination.as_deref(),
            Some(format!("{d}\\sub\\a.txt").as_str())
        );
        assert_eq!(
            (e[3].operation.as_str(), e[3].destination.as_deref()),
            ("Remove File", None)
        );
        // Undo by moving: back, never over something there; away, not deleted.
        let (a, a2) = (format!("{d}\\a.txt"), format!("{d}\\a2.txt"));
        std::fs::rename(&a, &a2).unwrap();
        move_path(&a2, &a).unwrap();
        assert!(std::path::Path::new(&a).exists() && !std::path::Path::new(&a2).exists());
        std::fs::write(&a2, "new").unwrap();
        assert!(move_path(&a2, &a).is_err(), "never over what is there");
        let kept = put_away(&a2, &dir.join("undo")).unwrap();
        assert!(std::path::Path::new(&kept).exists() && !std::path::Path::new(&a2).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_has_no_progress_records_and_errors_read_as_text() {
        let r = run(
            "Get-ChildItem -Path $env:SystemRoot -Filter win.ini | Out-Null; 'listed'; Write-Error 'no such thing'",
            Duration::from_secs(60),
        )
        .unwrap();
        assert!(r.output.contains("listed"), "{}", r.output);
        assert!(
            !r.output.contains("CLIXML") && !r.output.contains("<Obj"),
            "{}",
            r.output
        );
        assert!(r.output.contains("no such thing"), "{}", r.output);
        let xml = "#< CLIXML\r\n<Objs><Obj S=\"progress\"><TN/></Obj><S S=\"Error\">Cannot find path &apos;x&apos;._x000D__x000A_</S></Objs>";
        assert_eq!(plain_errors(xml), "Cannot find path 'x'.\n");
        assert_eq!(plain_errors("plain text"), "plain text");
    }

    #[test]
    fn powershell_reads_a_command_without_running_it() {
        let f =
            facts("rm .\\a.txt; Get-ChildItem | Select-Object -First 1; git status > C:\\out.txt")
                .unwrap();
        assert!(f.errors.is_empty(), "{f:?}");
        let rm = &f.commands[0];
        assert_eq!(
            (rm.resolved.as_str(), rm.verb.as_str(), rm.whatif),
            ("Remove-Item", "Remove", true)
        );
        assert_eq!(f.commands[1].verb, "Get");
        assert_eq!(f.commands[1].group, "Common");
        assert!(f.redirects);
        assert!(f.commands.iter().any(|c| c.name == "git"));
        let f = facts("[IO.File]::Delete('x'); & $sb").unwrap();
        assert!(f.members && f.dynamic);
        assert!(!facts("Get-ChildItem (").unwrap().errors.is_empty());
    }

    #[test]
    fn a_preview_names_what_would_change_and_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("buddy-cmd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("keep.txt");
        std::fs::write(&f, "hi").unwrap();
        let cmd = format!("Remove-Item -LiteralPath '{}'", f.display());
        let lines = preview(&cmd).unwrap();
        assert!(f.exists(), "a preview changes nothing");
        assert_eq!(targets(&lines), vec![f.display().to_string()], "{lines:?}");

        // Set aside, run for real, put back.
        let kept = set_aside(&targets(&lines), &dir.join("aside"));
        assert_eq!(kept.len(), 1);
        let r = run(&cmd, Duration::from_secs(30)).unwrap();
        assert_eq!(r.exit, 0, "{}", r.output);
        assert!(!f.exists());
        restore(&kept[0].1, &kept[0].0).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "hi");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_command_ends_at_its_first_error_and_a_look_goes_on() {
        let cmd = "Get-Item 'C:\\no such folder\\x'; 'after'";
        // The error quotes the whole command: only a line of its own counts.
        let went_on = |r: &Ran| r.output.lines().any(|l| l.trim() == "after");
        let r = run(cmd, Duration::from_secs(30)).unwrap();
        assert!(r.exit != 0 && !went_on(&r), "{r:?}");
        assert!(r.output.contains("no such folder"), "{r:?}");
        let r = read(cmd, Duration::from_secs(30)).unwrap();
        assert!(went_on(&r), "{r:?}");
    }

    #[test]
    fn a_command_with_an_empty_variable_or_half_a_path_is_caught_before_it_runs() {
        for (cmd, says) in [
            (
                "Set-Content 'C:\\a.txt' \"costs $22.00\"",
                "$22 was never given",
            ),
            ("'x' > a.txt", "'a.txt' is not a full path"),
        ] {
            let f = facts(cmd).unwrap();
            assert!(
                f.errors.iter().any(|e| e.contains(says)),
                "{cmd}: {:?}",
                f.errors
            );
        }
        for cmd in [
            "Set-Content 'C:\\a.txt' 'costs $22.00'",
            "$n = 2; \"$n of $($n + 1) in $env:TEMP on $PSHOME\"",
            "foreach ($f in 1..3) { $f }; 1..3 | ForEach-Object { $_ }",
            "function A($x) { $x }; $script:t = 1; $t",
            "Get-Item C:\\ -ErrorVariable bad; $bad",
            "'a' -match 'a' | Out-Null; $Matches; $cmd = 1; $cmd",
            "Get-ChildItem C:\\ 2> $null",
            "'x' > 'C:\\a.txt'",
        ] {
            assert_eq!(facts(cmd).unwrap().errors, Vec::<String>::new(), "{cmd}");
        }
        assert!(!facts("Get-ChildItem C:\\ 2> $null").unwrap().redirects);
        assert!(facts("Write-Output 1").unwrap().commands[0].passes);
    }

    #[test]
    fn a_file_named_without_its_folder_is_seen_in_the_preview() {
        assert!(names_no_folder(&preview("Set-Content a.txt 1").unwrap()));
        assert!(!names_no_folder(
            &preview("Set-Content 'C:\\a.txt' 1").unwrap()
        ));
    }

    #[test]
    fn a_command_past_its_time_is_ended() {
        let r = run("Start-Sleep -Seconds 30", Duration::from_millis(1500)).unwrap();
        assert!(r.timed_out);
    }
}
