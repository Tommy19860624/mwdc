param(
    [string]$Compiler = "$PSScriptRoot\..\Target\Inno\ISCC.exe",
    [string]$Output = "$PSScriptRoot\..\publish"
)
$ErrorActionPreference = 'Stop'
$version = (Select-String -Path "$PSScriptRoot\Cargo.toml" -Pattern '^version = "([0-9.]+)"').Matches[0].Groups[1].Value
$payload = (Resolve-Path "$PSScriptRoot\..\publish\MWDC.exe").Path
if ((Get-Item $payload).VersionInfo.FileVersion -ne "$version.0") { throw 'Version mismatch' }
if (!(Test-Path $Compiler)) {
    $Compiler = (Get-Command ISCC.exe -ErrorAction Stop).Source
}
& $Compiler "/DAppVersion=$version" "/DPayload=$payload" "/O$Output" "$PSScriptRoot\MWDC.iss"
if ($LASTEXITCODE -ne 0) { throw 'Installer build failed' }