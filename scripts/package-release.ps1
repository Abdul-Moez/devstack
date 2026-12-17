# Package the same signed or unsigned payload used by Inno Setup.
param([Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dist = Join-Path $root 'dist'
$release = Join-Path $root 'target\release'
$zip = Join-Path $dist "devstack-portable-$Version.zip"
$setup = Join-Path $dist "devstack-setup-$Version.exe"
$files = @((Join-Path $release 'devstack.exe'), (Join-Path $release 'ds.exe'), (Join-Path $root 'LICENSE'))
foreach ($exe in @($setup, $files[0], $files[1])) {
    $info = (Get-Item -LiteralPath $exe).VersionInfo
    $actual = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart)"
    if ($actual -ne $Version) { throw "Expected version $Version in $exe but found $actual." }
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
Add-Type -AssemblyName System.IO.Compression
$temp = Join-Path $dist "devstack-portable-$Version-$([guid]::NewGuid()).zip"
$archive = [IO.Compression.ZipFile]::Open($temp, [IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($file in $files) {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file, [IO.Path]::GetFileName($file))
    }
} finally { $archive.Dispose() }
Move-Item -LiteralPath $temp -Destination $zip -Force
$lines = foreach ($item in @($setup, $zip)) {
    '{0}  {1}' -f (Get-FileHash -LiteralPath $item -Algorithm SHA256).Hash.ToLowerInvariant(), [IO.Path]::GetFileName($item)
}
[IO.File]::WriteAllLines((Join-Path $dist "devstack-$Version-SHA256SUMS.txt"), [string[]]$lines, [Text.Encoding]::ASCII)
