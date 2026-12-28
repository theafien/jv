# Installs jv for the current user on Windows:
#   irm https://github.com/theafien/jv/releases/latest/download/install.ps1 | iex

function Install-Jv {
    $ErrorActionPreference = 'Stop'
    # Downloads are very slow in Windows PowerShell while it shows progress.
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $releases = 'https://github.com/theafien/jv/releases'
    if ($env:JV_RELEASES_URL) { $releases = $env:JV_RELEASES_URL }
    # A 32-bit PowerShell only knows the real processor from the second variable.
    $processor = $env:PROCESSOR_ARCHITECTURE
    if ($env:PROCESSOR_ARCHITEW6432) { $processor = $env:PROCESSOR_ARCHITEW6432 }
    $arch = switch ($processor) {
        'AMD64' { 'x64' }
        'ARM64' { 'aarch64' }
        default { throw "$processor is not supported" }
    }

    $dir = Join-Path ([IO.Path]::GetTempPath()) "jv-$([Guid]::NewGuid())"
    New-Item -ItemType Directory $dir | Out-Null
    try {
        $sums = Join-Path $dir 'sums'
        Invoke-WebRequest "$releases/latest/download/SHA256SUMS" -OutFile $sums -UseBasicParsing
        $match = Get-Content $sums |
            Select-String "^([0-9a-f]{64}) [ *](jv-(.+)-windows-$arch\.zip)$" |
            Select-Object -First 1
        if (-not $match) { throw "there is no release of jv for windows-$arch" }
        $expected, $name, $version = $match.Matches[0].Groups[1..3].Value

        Write-Host "Downloading jv $version"
        $archive = Join-Path $dir $name
        Invoke-WebRequest "$releases/download/v$version/$name" -OutFile $archive -UseBasicParsing
        if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $expected) {
            throw "$name does not match its checksum"
        }
        Expand-Archive $archive $dir
        & (Join-Path $dir "jv-$version-windows-$arch\jv.exe") self install
        if ($LASTEXITCODE -ne 0) { throw 'jv could not install itself' }
    }
    finally {
        Remove-Item -Recurse -Force $dir
    }
}

# Everything is in a function, so that half a download does nothing.
Install-Jv
