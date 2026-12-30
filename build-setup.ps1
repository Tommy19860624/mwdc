$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "([0-9.]+)"').Matches[0].Groups[1].Value
$publish = Join-Path $root '..\publish'
$exe = Join-Path $publish 'MWDC.exe'
if ((Get-Item $exe).VersionInfo.FileVersion -ne "$version.0") { throw 'Version mismatch' }
$source = Join-Path $env:TEMP ("MWDC-" + [guid]::NewGuid() + '.cs')
try {
    $text = [IO.File]::ReadAllText("$root\Setup.cs").Replace('VERSION', $version)
    [IO.File]::WriteAllText($source, $text)
    & "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /codepage:65001 /optimize+ "/win32icon:$root\assets\app.ico" "/resource:$exe,mwdc_payload.exe" "/out:$publish\MWDC-Setup-$version.exe" $source
    if ($LASTEXITCODE -ne 0) { throw 'Installer build failed' }
} finally {
    Remove-Item -LiteralPath $source -ErrorAction SilentlyContinue
}