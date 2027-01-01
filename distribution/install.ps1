# Windows x64. Run in PowerShell with irm <url>/install.ps1 | iex.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    if ($arch -ne 'AMD64') { throw "hertc requires Windows x64, found $arch" }
    $base = if ($env:HERDC_RELEASES_URL) { $env:HERDC_RELEASES_URL.TrimEnd('/') } else { 'https://raw.githubusercontent.com/miko-mepro/HerTc/HEAD/distribution' }
    $dir = if ($env:HERDC_INSTALL_DIR) { $env:HERDC_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\hertc' }
    $dir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($dir)
    if ($dir.Contains(';')) { throw 'Install directory cannot contain a semicolon' }
    $state = if ($env:XDG_STATE_HOME) { $env:XDG_STATE_HOME } else { Join-Path $HOME '.local\state' }
    $state = Join-Path $state 'hertc'
    $utf8 = [Text.UTF8Encoding]::new($false)
    function Download($url, $path) {
        if ($url -notmatch '^(https|file)://') { throw 'Expected an HTTPS or local file URL' }
        curl.exe -fsSL --retry 3 --connect-timeout 15 --max-time 300 --output $path -- $url
        if ($LASTEXITCODE) { throw "Download failed: $url" }
    }
    function Add-InstallPath([string]$directory) {
        function Contains-Directory([string]$list) {
            foreach ($entry in $list.Split(';')) {
                if ([Environment]::ExpandEnvironmentVariables($entry.Trim().Trim('"')).TrimEnd('\') -ieq $directory.TrimEnd('\')) { return $true }
            }
            return $false
        }
        if (!(Contains-Directory $env:Path)) { $env:Path = "$directory;$env:Path" }
        # Preserve REG_EXPAND_SZ and literal %VARIABLES% in the user's Path.
        $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
        try {
            $raw = [string]$key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            if (Contains-Directory $raw) { return }
            $kind = if ($key.GetValueNames() -contains 'Path') { $key.GetValueKind('Path') } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }
            $value = if ($raw) { "$directory;$raw" } else { $directory }
            $key.SetValue('Path', $value, $kind)
        } finally { $key.Close() }
        # Notify Explorer of the environment change without rewriting Path.
        $marker = 'HERTC_INSTALL_' + [Guid]::NewGuid().ToString('N')
        [Environment]::SetEnvironmentVariable($marker, '1', 'User')
        [Environment]::SetEnvironmentVariable($marker, $null, 'User')
    }
    function Save-State($path, $data) {
        [IO.File]::WriteAllText($path, ($data | ConvertTo-Json -Depth 12), $utf8)
    }
    [IO.Directory]::CreateDirectory($dir) | Out-Null
    $tmp = Join-Path $dir ([IO.Path]::GetRandomFileName())
    [IO.Directory]::CreateDirectory($tmp) | Out-Null
    try {
        Download "$base/latest.json" "$tmp\latest.json"
        $manifest = [IO.File]::ReadAllText("$tmp\latest.json", $utf8) | ConvertFrom-Json
        $release = $manifest
        if ($env:HERDC_VERSION) {
            $version = $env:HERDC_VERSION -replace '^v',''
            if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid HERDC_VERSION' }
            $release = $manifest.releases.$version
        }
        $asset = $release.assets.'windows-x86_64'
        if ($asset.sha256 -notmatch '^[a-f0-9]{64}$' -or $release.version -notmatch '^\d+\.\d+\.\d+$') { throw 'No valid Windows x64 build for this version' }
        $coreDir = if ($env:HC_INSTALL_DIR) { $env:HC_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\herdr-core' }
        $coreDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($coreDir)
        $hc = Join-Path $coreDir 'hc.exe'
        if (!$env:HC_INSTALL_DIR) {
            $found = Get-Command hc.exe -CommandType Application -ErrorAction SilentlyContinue
            if ($found) { $hc = $found.Source }
        }
        if (Test-Path -LiteralPath $hc -PathType Leaf) {
            & $hc update
            if ($LASTEXITCODE) { throw "hc update failed: $hc" }
        } else {
            $coreUrl = if ($env:HERDC_CORE_URL) { $env:HERDC_CORE_URL } else { 'https://releases.herdr.dev/core/install.ps1' }
            Download $coreUrl "$tmp\core.ps1"
            & ([scriptblock]::Create([IO.File]::ReadAllText("$tmp\core.ps1", $utf8)))
            if (!(Test-Path -LiteralPath $hc -PathType Leaf)) {
                throw "The core installer did not provide $hc. Check HC_INSTALL_DIR and other hc commands."
            }
        }
        Add-InstallPath (Split-Path -Parent $hc)
        $hcVersion = (& $hc --version) -join ' '
        if ($LASTEXITCODE -or $hcVersion -notmatch '(\d+\.\d+\.\d+)' -or [version]$Matches[1] -lt [version]$manifest.core_min_version) { throw "Expected hc >= $($manifest.core_min_version), found $hcVersion" }
        $exe = Join-Path $dir 'hertc.exe'
        Download $asset.url "$tmp\hertc.exe"
        if ((Get-FileHash -LiteralPath "$tmp\hertc.exe" -Algorithm SHA256).Hash -ne $asset.sha256) { throw 'SHA-256 mismatch. Existing installation unchanged.' }
        $revision = [uint32]$release.revision
        $label = "hertc $($release.version)"
        if ($revision -eq 1) { $label += ' (fix)' }
        elseif ($revision -gt 1) { $label += " (fix $revision)" }
        if ((& "$tmp\hertc.exe" --version) -ne $label -or $LASTEXITCODE) { throw 'Unexpected hertc version' }
        if (Test-Path -LiteralPath $exe) { [IO.File]::Replace("$tmp\hertc.exe", $exe, "$tmp\previous.exe") }
        else { [IO.File]::Move("$tmp\hertc.exe", $exe) }
        [IO.Directory]::CreateDirectory($state) | Out-Null
        $ann = Join-Path $state 'product-announcements.json'
        $seen = @()
        if (Test-Path -LiteralPath $ann) { $seen = @(([IO.File]::ReadAllText($ann, $utf8) | ConvertFrom-Json).seen) }
        Save-State $ann @{latest=$release.announcement; seen=$seen}
        $command = if ($null -eq $release.revision) { "irm $base/install.ps1 | iex" } else { "hertc update" }
        Save-State "$state\release-notes.json" @{version=$release.version; revision=$revision; body=$release.notes; update_install_command=$command}
        Add-InstallPath $dir
        Write-Host "Installed hertc $($release.version) at $exe"
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force
    }
}
