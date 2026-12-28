# For PowerShell. Use it with: .jvenv\bin\activate.ps1

if ($env:JV_ENV -and (Test-Path function:deactivate)) { deactivate }

$env:JV_ENV = Split-Path -Parent $PSScriptRoot
$global:_JV_OLD = @{}
foreach ($name in 'PATH', 'JAVA_HOME', 'MAVEN_HOME', 'GRADLE_HOME', 'GROOVY_HOME') {
    $global:_JV_OLD[$name] = [Environment]::GetEnvironmentVariable($name)
}

function global:deactivate {
    foreach ($name in $global:_JV_OLD.Keys) {
        # Assigning $null removes the variable.
        [Environment]::SetEnvironmentVariable($name, $global:_JV_OLD[$name])
    }
    Remove-Item env:JV_ENV -ErrorAction SilentlyContinue
    Remove-Variable _JV_OLD -Scope Global
    Remove-Item function:deactivate
}

# The last one ends up first in PATH.
foreach ($tool in 'groovy', 'gradle', 'maven', 'java') {
    $folder = Join-Path $env:JV_ENV $tool
    if (Test-Path $folder) {
        [Environment]::SetEnvironmentVariable("$($tool.ToUpper())_HOME", $folder)
        $env:PATH = (Join-Path $folder 'bin') + [IO.Path]::PathSeparator + $env:PATH
    }
}
