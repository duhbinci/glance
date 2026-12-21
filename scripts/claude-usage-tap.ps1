# Claude Code status line wrapper for Windows: saves the plan usage Claude Code hands to the status line, then runs
# the status line command you had before. Use it as the statusLine command in ~/.claude/settings.json:
#   powershell -NoProfile -File C:\path\to\claude-usage-tap.ps1 <original command and arguments>
# Reads stdin once and writes ONLY {"fiveHour": {"pct", "resetsAt"} | null, "sevenDay": {...} | null, "at"} (percent
# 0-100, reset and write times in Unix milliseconds) to $env:CLAUDE_USAGE_FILE, default
# %LOCALAPPDATA%\Glance\claude-usage.json, atomically, and only when the input has rate_limits (a missing value
# never overwrites good data). Nothing else from the input is kept and no token is read. The same stdin goes to the
# original command, whose output is printed; with no original command nothing is printed. A failure here never
# fails the status line.
param([Parameter(ValueFromRemainingArguments = $true)][string[]]$Original)

$ErrorActionPreference = 'SilentlyContinue'
$text = [Console]::In.ReadToEnd()

function Get-Window($w) {
    if ($w -and $w.used_percentage -is [ValueType] -and $w.resets_at -is [ValueType]) {
        [ordered]@{ pct = [double]$w.used_percentage; resetsAt = [long]([double]$w.resets_at * 1000) }
    }
}

try {
    $limits = ($text | ConvertFrom-Json).rate_limits
    if ($limits) {
        $five = Get-Window $limits.five_hour
        $seven = Get-Window $limits.seven_day
        if ($five -or $seven) {
            $file = $env:CLAUDE_USAGE_FILE
            if (-not $file) { $file = Join-Path $env:LOCALAPPDATA 'Glance\claude-usage.json' }
            $json = [ordered]@{ fiveHour = $five; sevenDay = $seven; at = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() } |
                ConvertTo-Json -Compress -Depth 3
            $folder = Split-Path -Parent $file
            if ($folder) { New-Item -ItemType Directory -Force -Path $folder | Out-Null }
            $temp = "$file.$PID.tmp"
            [IO.File]::WriteAllText($temp, $json, (New-Object Text.UTF8Encoding($false)))
            Move-Item -Force -LiteralPath $temp -Destination $file
        }
    }
} catch { }

if ($Original -and $Original.Count -gt 0) {
    $OutputEncoding = New-Object Text.UTF8Encoding($false)
    $rest = @($Original | Select-Object -Skip 1)
    $text | & $Original[0] @rest
}
exit 0
