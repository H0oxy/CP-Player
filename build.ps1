param([switch]$Installer)
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot

# Avoid embedding the builder's profile and checkout in release diagnostics.
$oldFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $flags = @()
    if ($oldFlags) { $flags += $oldFlags }
    elseif ($env:RUSTFLAGS) { $flags += $env:RUSTFLAGS.Trim() -split '\s+' }
    $flags += "--remap-path-prefix=$PSScriptRoot=cp-player"
    if ($env:CARGO_HOME) { $flags += "--remap-path-prefix=$env:CARGO_HOME=cargo" }
    $flags += "--remap-path-prefix=$HOME=home"
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'Cargo build failed' }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $oldFlags
}

$meta = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'Cannot read Cargo metadata' }

$out = Join-Path $PSScriptRoot 'dist\CP_Player'
$helpers = Join-Path $out 'tools'
$cache = Join-Path $PSScriptRoot 'build\rust-tools'
New-Item -ItemType Directory -Force -Path $helpers,$cache | Out-Null
$yt = Join-Path $cache 'yt-dlp.exe'
$sha = 'f5389d3698ecde4ef06f4e6b1ce0294fe9ac1396228c8990b8d3416d6d177a7d'
if (!(Test-Path -LiteralPath $yt)) {
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -UseBasicParsing -Uri 'https://github.com/yt-dlp/yt-dlp/releases/download/2026.10.26/yt-dlp.exe' -OutFile $yt
}
function Assert-PlayerToolHash([string]$Path, [string]$Digest, [string]$Version) {
    $file = [IO.File]::OpenRead($Path)
    $algorithm = [Security.Cryptography.SHA256]::Create()
    try {
        $actual = [BitConverter]::ToString($algorithm.ComputeHash($file)).Replace('-', '')
        if ($actual -ne $Digest) { throw "Unexpected SHA256 for $Path. Expected $Version ($Digest)" }
    } finally {
        $file.Dispose()
        $algorithm.Dispose()
    }
}
Assert-PlayerToolHash $yt $sha 'yt-dlp 2026.10.26'
$tools = @{
    'ffmpeg.exe' = @('3256173f3f8bffd7df12227c68adf68025edb1832273a9530688a7bb1ed8edec', 'FFmpeg 9.0.2 essentials_build (Gyan)')
    'deno.exe' = @('924397800533d3eb0ed0c889b20ad70e18b970d93acd8135bc043f425e528266', 'Deno 2.9.8 x86_64-pc-windows-msvc')
}
foreach ($name in 'ffmpeg.exe','deno.exe') {
    $source = Join-Path $cache $name
    if (!(Test-Path -LiteralPath $source)) {
        $source = (Get-Command $name -CommandType Application | Select-Object -First 1).Source
    }
    Assert-PlayerToolHash $source $tools[$name][0] $tools[$name][1]
    Copy-Item -LiteralPath $source -Destination (Join-Path $helpers $name) -Force
}
Copy-Item -LiteralPath $yt -Destination $helpers -Force
Copy-Item -LiteralPath (Join-Path $meta.target_directory 'release\cp-player.exe') -Destination (Join-Path $out 'CP_Player.exe') -Force
$guide = 'Гайд.html'
Copy-Item -LiteralPath (Join-Path $PSScriptRoot "guide\$guide") -Destination $out -Force
Write-Host "Portable build in $out"

# Archive only distribution files. The portable folder may already contain
# a user's playlists, settings, log and Twitch token.
$version = $meta.packages[0].version
$archive = Join-Path $PSScriptRoot "dist\CP_Player_Portable_$version.zip"
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$stream = [IO.File]::Create("$archive.tmp")
try {
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($file in 'CP_Player.exe',$guide,'tools/yt-dlp.exe','tools/ffmpeg.exe','tools/deno.exe') {
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip, (Join-Path $out $file), "CP_Player/$file"
            ) | Out-Null
        }
    } finally {
        $zip.Dispose()
    }
} finally {
    $stream.Dispose()
}
Move-Item -LiteralPath "$archive.tmp" -Destination $archive -Force
Write-Host "Portable ZIP in $archive"

if ($Installer) {
    $iscc = Join-Path $HOME 'AppData\Local\Programs\Inno Setup 6\ISCC.exe'
    if (!(Test-Path -LiteralPath $iscc)) { $iscc = Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe' }
    if (!(Test-Path -LiteralPath $iscc)) { throw 'Inno Setup 6 is required' }
    & $iscc '/Q' "/DAppVersion=$version" installer.iss
    if ($LASTEXITCODE) { throw 'Inno Setup failed' }
    Write-Host "Installer in dist\CP_Player_Setup_$version.exe"
}
