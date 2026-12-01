$ErrorActionPreference = 'Stop'

try {
    $version = $env:WOWTYPE_VERSION
    $yes = -not [string]::IsNullOrEmpty($env:WOWTYPE_YES)
    $help = $false
    $uninstall = $false
    for ($i = 0; $i -lt $args.Count; $i++) {
        switch -Regex ($args[$i]) {
            '^--?(help|h|\?)$' { $help = $true; break }
            '^--?(yes|y)$' { $yes = $true; break }
            '^--?uninstall$' { $uninstall = $true; break }
            '^--?version$' {
                $i++
                if ($i -ge $args.Count -or $args[$i].StartsWith('-')) { throw 'Version requires a value.' }
                $version = $args[$i]
                break
            }
            default { throw "Unknown argument: $($args[$i])" }
        }
    }
    if ($help) {
        Write-Host 'Usage: install.ps1 [-Version <release>] [-Yes] [-Help] [-Uninstall]'
        Write-Host 'Version selects a release (default: latest); Yes accepts defaults or runs the Windows installer silently.'
        Write-Host 'Uninstall is not supported by this entry point.'
        exit 0
    }
    if ($uninstall) { throw 'Uninstall is not supported by this entry point. Use the installed application or system package manager.' }
    if ($version -and $version -notmatch '^v?[a-zA-Z0-9][a-zA-Z0-9._+~^-]*$') { throw 'Invalid release version.' }
    if ($version) { $env:WOWTYPE_VERSION = $version }
    if ($yes) { $env:WOWTYPE_YES = '1' }
    $repo = if ($env:WOWTYPE_REPO) { $env:WOWTYPE_REPO } else { 'Gloridust/WowType' }
    if ($repo -notmatch '^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$') { throw 'Invalid WOWTYPE_REPO.' }

    $windows = $env:OS -eq 'Windows_NT'
    $temp = Join-Path ([IO.Path]::GetTempPath()) ('wowtype-install-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $temp | Out-Null
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        if (-not $windows) {
            $script = Join-Path $PSScriptRoot 'install.sh'
            if (-not (Test-Path -LiteralPath $script)) {
                $script = Join-Path $temp 'install.sh'
                Invoke-WebRequest -UseBasicParsing -Uri "https://raw.githubusercontent.com/$repo/main/install.sh" -OutFile $script
            }
            & bash $script
            if ($LASTEXITCODE -ne 0) { throw "install.sh failed with exit code $LASTEXITCODE." }
        } else {
            if (-not [Environment]::Is64BitOperatingSystem -or $env:PROCESSOR_ARCHITECTURE -eq 'ARM64' -or $env:PROCESSOR_ARCHITEW6432 -eq 'ARM64') {
                throw 'The released Windows installer supports x64 only.'
            }
            if (-not $version) {
                $release = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/$repo/releases/latest" -Headers @{ 'User-Agent' = 'WowType-installer' }
                $version = $release.tag_name
            }
            if ($version -notmatch '^v?[a-zA-Z0-9][a-zA-Z0-9._+~^-]*$') { throw 'Invalid release version.' }
            $number = $version -replace '^v', ''
            $tag = 'v' + $number
            $package = "WowType-$number-windows-x64-setup.exe"
            $base = "https://github.com/$repo/releases/download/$tag"
            $sums = Join-Path $temp 'SHA256SUMS'
            $setup = Join-Path $temp $package
            Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sums
            $pattern = '^([a-fA-F0-9]{64})\s+\*?' + [regex]::Escape($package) + '$'
            $matches = @(Get-Content -LiteralPath $sums | Where-Object { $_ -match $pattern })
            if ($matches.Count -ne 1) { throw "Missing or duplicate checksum for $package." }
            $expected = ([regex]::Match($matches[0], $pattern)).Groups[1].Value
            Invoke-WebRequest -UseBasicParsing -Uri "$base/$package" -OutFile $setup
            if ((Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash -ne $expected) { throw "Checksum mismatch for $package." }
            $options = @('/NORESTART')
            if ($yes) { $options += @('/VERYSILENT', '/SUPPRESSMSGBOXES') }
            $process = Start-Process -FilePath $setup -ArgumentList $options -Verb RunAs -Wait -PassThru
            if ($process.ExitCode -ne 0) { throw "Installer failed with exit code $($process.ExitCode)." }
        }
    } finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
