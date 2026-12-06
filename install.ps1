# keymesh installer for Windows.
#
#   irm https://raw.githubusercontent.com/MaedaArthur/keymesh/main/install.ps1 | iex
#
# Downloads the NSIS setup from the GitHub release and installs it silently
# for the current user (no admin prompt), writes `start_at_login` to
# %APPDATA%\keymesh\config.toml (keymesh adds or removes its login item from
# that on launch) and starts keymesh.
#
# `iex` takes no arguments, so the options are environment variables:
#   $env:KEYMESH_YES = 1            don't ask questions; accept the defaults
#   $env:KEYMESH_NO_AUTOSTART = 1   don't start keymesh at login
#   $env:KEYMESH_VERSION = 'v0.1.0' install that release instead of the latest
#   $env:KEYMESH_NO_LAUNCH = 1      don't start keymesh after installing
#   $env:KEYMESH_DRY_RUN = 1        show what would happen; change nothing
#   $env:KEYMESH_UNINSTALL = 1      remove keymesh and its login item (keeps your settings)
#   $env:KEYMESH_PACKAGE = 'C:\path\to\keymesh_windows_x64-setup.exe'  install a local file
#
# Everything runs from Install-Keymesh, called on the last lines. It never
# calls `exit`, which would close the PowerShell window it was pasted into.

function Install-Keymesh {
    $ErrorActionPreference = 'Stop'
    # Invoke-WebRequest is many times slower with its progress bar on (PS 5.1).
    $ProgressPreference = 'SilentlyContinue'

    $repo = 'MaedaArthur/keymesh'
    $asset = 'keymesh_windows_x64-setup.exe'

    function Test-Flag([string]$name) {
        $value = [Environment]::GetEnvironmentVariable($name)
        return [bool]$value -and $value -notin @('0', 'false', 'no')
    }
    $yes = Test-Flag 'KEYMESH_YES'
    $dryRun = Test-Flag 'KEYMESH_DRY_RUN'
    $launch = -not (Test-Flag 'KEYMESH_NO_LAUNCH')
    $autostart = if (Test-Flag 'KEYMESH_NO_AUTOSTART') { $false } else { $null }
    $version = "$env:KEYMESH_VERSION"
    if ($version -and -not $version.StartsWith('v')) { $version = "v$version" }

    function Write-Step([string]$text) { Write-Host '==> ' -NoNewline -ForegroundColor Cyan; Write-Host $text }
    function Write-Note([string]$text) { Write-Host "    $text" }
    # Runs a change, or describes it under KEYMESH_DRY_RUN.
    function Invoke-Change([string]$what, [scriptblock]$change) {
        if ($dryRun) { Write-Note "would $what" } else { & $change }
    }

    # Read-Host works under `irm | iex`; with KEYMESH_YES or no console to
    # ask on, the answer is the default.
    function Confirm-Choice([string]$question, [bool]$default) {
        if ($yes -or [Console]::IsInputRedirected -or -not [Environment]::UserInteractive) { return $default }
        $hint = if ($default) { '[Y/n]' } else { '[y/N]' }
        $reply = Read-Host "$question $hint"
        if ($reply -match '^[Yy]') { return $true }
        if ($reply -match '^[Nn]') { return $false }
        return $default
    }

    # The NSIS uninstall entry, wherever the setup registered it.
    function Get-UninstallEntry {
        $roots = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
                 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
        foreach ($root in $roots) {
            $entry = Get-ChildItem $root -ErrorAction SilentlyContinue |
                Get-ItemProperty -ErrorAction SilentlyContinue |
                Where-Object { $_.DisplayName -eq 'keymesh' } |
                Select-Object -First 1
            if ($entry) { return $entry }
        }
        return $null
    }

    function Get-UninstallerPath($entry) {
        if (-not $entry -or -not $entry.UninstallString) { return $null }
        return ($entry.UninstallString -replace '^"([^"]+)".*$', '$1')
    }

    function Stop-Keymesh {
        $running = Get-Process -Name keymesh -ErrorAction SilentlyContinue
        if (-not $running) { return }
        Write-Step 'Quitting the running keymesh'
        Invoke-Change 'stop keymesh.exe' { $running | Stop-Process -Force; $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue }
    }

    # Sets the top-level `start_at_login` key, keeping everything else in the
    # file (and its line endings). A key inside a [table] isn't ours.
    function Set-StartAtLogin([bool]$on) {
        $dir = Join-Path $env:APPDATA 'keymesh'
        $file = Join-Path $dir 'config.toml'
        $line = 'start_at_login = ' + $(if ($on) { 'true' } else { 'false' })
        if ($dryRun) { Write-Note "would set '$line' in $file"; return }
        $utf8 = New-Object System.Text.UTF8Encoding $false   # no BOM: TOML parsers dislike it
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        if (-not (Test-Path $file)) {
            [IO.File]::WriteAllText($file, "# Written by the keymesh installer.`r`n$line`r`n", $utf8)
            return
        }
        $text = [IO.File]::ReadAllText($file)
        $newline = if ($text.Contains("`r`n")) { "`r`n" } else { "`n" }
        $lines = [Collections.Generic.List[string]]($text -split '\r?\n')
        $found = $false
        for ($i = 0; $i -lt $lines.Count; $i++) {
            if ($lines[$i] -match '^\s*\[') { break }
            if ($lines[$i] -match '^\s*start_at_login\s*=') { $lines[$i] = $line; $found = $true }
        }
        if (-not $found) { $lines.Insert(0, $line) }
        [IO.File]::WriteAllText($file, ($lines -join $newline), $utf8)
    }

    function Remove-LoginItem {
        $run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
        $approved = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
        if (Get-ItemProperty $run -Name keymesh -ErrorAction SilentlyContinue) {
            Invoke-Change 'remove the login item' {
                Remove-ItemProperty $run -Name keymesh
                Remove-ItemProperty $approved -Name keymesh -ErrorAction SilentlyContinue
            }
            if (-not $dryRun) { Write-Note 'removed the login item' }
        }
    }

    function Uninstall-Keymesh {
        Write-Step 'Uninstalling keymesh'
        Stop-Keymesh
        $uninstaller = Get-UninstallerPath (Get-UninstallEntry)
        if ($uninstaller -and (Test-Path $uninstaller)) {
            $appDir = Split-Path $uninstaller
            Invoke-Change "run $uninstaller /S" {
                Start-Process -FilePath $uninstaller -ArgumentList '/S' -Wait
                # NSIS uninstallers hand off to a copy of themselves and return
                # at once; wait for the real work to finish.
                for ($i = 0; $i -lt 60 -and (Test-Path (Join-Path $appDir 'keymesh.exe')); $i++) { Start-Sleep -Milliseconds 500 }
                if (Test-Path (Join-Path $appDir 'keymesh.exe')) { throw "the uninstaller didn't remove $appDir" }
                Write-Note "removed $appDir"
            }
        } else {
            Write-Note "keymesh isn't installed; nothing to remove."
        }
        Remove-LoginItem
        Write-Host ''
        Write-Host "Your settings are still in $env:APPDATA\keymesh; delete that folder to remove them too."
    }

    if (-not [Environment]::Is64BitOperatingSystem) { throw 'keymesh needs 64-bit Windows.' }

    if (Test-Flag 'KEYMESH_UNINSTALL') { Uninstall-Keymesh; return }

    $work = Join-Path ([IO.Path]::GetTempPath()) ('keymesh-install-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
    try {
        if ($env:KEYMESH_PACKAGE) {
            $setup = (Resolve-Path $env:KEYMESH_PACKAGE).Path
            if ($setup -notlike '*.exe') { throw "KEYMESH_PACKAGE must be the NSIS setup .exe: $setup" }
            Write-Step "Using local package $setup"
        } else {
            $url = if ($version) { "https://github.com/$repo/releases/download/$version/$asset" }
                   else { "https://github.com/$repo/releases/latest/download/$asset" }
            $label = if ($version) { $version } else { '(latest)' }
            Write-Step "Downloading keymesh $label"
            $setup = Join-Path $work $asset
            if ($dryRun) {
                Write-Note "would download $url"
            } else {
                New-Item -ItemType Directory -Force -Path $work | Out-Null
                # Windows PowerShell 5.1 may not offer TLS 1.2 by default.
                [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
                try {
                    Invoke-WebRequest -Uri $url -OutFile $setup -UseBasicParsing
                } catch {
                    $hint = if ($version) { " (is $version a keymesh release?)" } else { '' }
                    throw "couldn't download $url$hint"
                }
            }
        }

        Write-Step 'Installing keymesh for this user (no admin needed)'
        Stop-Keymesh
        Invoke-Change "run $setup /S" {
            $process = Start-Process -FilePath $setup -ArgumentList '/S' -Wait -PassThru
            if ($process.ExitCode -ne 0) { throw "the setup failed (exit code $($process.ExitCode))." }
        }
        $exe = Join-Path $env:LOCALAPPDATA 'keymesh\keymesh.exe'
        $uninstaller = Get-UninstallerPath (Get-UninstallEntry)
        if ($uninstaller) { $exe = Join-Path (Split-Path $uninstaller) 'keymesh.exe' }
        if (-not $dryRun -and -not (Test-Path $exe)) { throw "the setup finished but $exe isn't there." }

        if ($null -eq $autostart) { $autostart = Confirm-Choice 'Start keymesh at login?' $true }
        Set-StartAtLogin $autostart

        if ($launch) {
            Write-Step 'Starting keymesh'
            Invoke-Change "start $exe" { Start-Process -FilePath $exe }
        }
    } finally {
        if (Test-Path $work) { Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue }
    }

    Write-Host ''
    if ($dryRun) { Write-Host 'Dry run: nothing was changed.'; return }
    Write-Host 'keymesh is installed.' -ForegroundColor Green
    Write-Host 'It lives in the system tray, at the bottom right of the taskbar (it may be'
    Write-Host 'behind the ^ arrow; drag it out to keep it visible).'
    if ($autostart) { Write-Host 'It starts at login; turn that off from its menu (Start at login).' }
    Write-Host "Uninstall: `$env:KEYMESH_UNINSTALL=1; irm https://raw.githubusercontent.com/$repo/main/install.ps1 | iex"
}

try {
    Install-Keymesh
} catch {
    Write-Host "error: $($_.Exception.Message)" -ForegroundColor Red
    # Run as a file (CI, or `powershell -File`): fail the process. Pasted
    # into a console through iex: just report, keep the window open.
    if ($PSCommandPath) { exit 1 }
}
