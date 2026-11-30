# Rebuilds src-tauri/bin/TgWsProxyHeadless.exe from the pinned proxy/ snapshot
# in this folder (headless, onefile, console; no GUI code is involved).
#
# Upstream: https://github.com/Flowseal/tg-ws-proxy tag v1.12.0
# Commit:   see PINNED_COMMIT.txt
#
# To pull in upstream changes: re-download proxy/*.py and LICENSE from the new
# tag, update PINNED_COMMIT.txt and the pins below (they mirror upstream
# pyproject.toml for Windows / py>=3.9), then run this script again.

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path

# Runtime deps imported by proxy/*.py: certifi, httpx (+ h2 via [http2]),
# cryptography (proxy/_aes.py). psutil/Pillow are GUI-only, not needed here.
$deps = @(
    'certifi==2026.11.20',
    'httpx[http2]==0.28.1',   # brings h2==4.4.1
    'cryptography==46.0.5'
)
$buildDeps = @('pyinstaller==6.22.3')

function Invoke-Checked {
    param([string]$Exe, [string[]]$CmdArgs, [string]$What)
    & $Exe @CmdArgs
    if ($LASTEXITCODE -ne 0) { throw ($What + ' failed with exit code ' + $LASTEXITCODE) }
}

if (-not (Test-Path (Join-Path $here 'venv\Scripts\python.exe'))) {
    Invoke-Checked python @('-m', 'venv', (Join-Path $here 'venv')) 'python -m venv'
}
$py = Join-Path $here 'venv\Scripts\python.exe'

Invoke-Checked $py (@('-m', 'pip', 'install', '--disable-pip-version-check', '-q') + $deps + $buildDeps) 'pip install'

Push-Location $here
try {
    foreach ($name in @('build', 'dist')) {
        $outputPath = [IO.Path]::GetFullPath((Join-Path $here $name))
        if ((Split-Path -Parent $outputPath) -ne [IO.Path]::GetFullPath($here)) {
            throw 'Build output is outside the build directory'
        }
        if (Test-Path -LiteralPath $outputPath) {
            Remove-Item -LiteralPath $outputPath -Recurse -Force
        }
    }
    $spec = Join-Path $here 'TgWsProxyHeadless.spec'
    if (Test-Path -LiteralPath $spec) { Remove-Item -LiteralPath $spec -Force }
    Invoke-Checked $py @('-m', 'PyInstaller', '--onefile', '--name', 'TgWsProxyHeadless', '--console',
        '--distpath', 'dist', '--workpath', 'build', '--specpath', '.', '--noconfirm',
        '--hidden-import', 'h2', 'headless_entry.py') 'PyInstaller'
} finally {
    Pop-Location
}

$exe = Join-Path $here 'dist\TgWsProxyHeadless.exe'
if (-not (Test-Path $exe)) { throw 'dist\TgWsProxyHeadless.exe was not produced' }

# Smoke test: --help must print usage and exit with code 0 within 20 s.
# Run via Python subprocess for reliable rc/stdout/stderr: PowerShell's
# Start-Process -PassThru WaitForExit/ExitCode proved unreliable here.
$smokePy = @'
import subprocess, sys
try:
    r = subprocess.run([sys.argv[1], '--help'], capture_output=True, timeout=20)
except subprocess.TimeoutExpired:
    sys.stderr.write('smoke test timeout after 20 s\n')
    sys.exit(124)
sys.stdout.buffer.write(r.stdout)
sys.stderr.buffer.write(r.stderr)
sys.exit(r.returncode)
'@
$prevEap = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
$helpText = (& $py -c $smokePy $exe 2>&1 | Out-String)
$helpRc = $LASTEXITCODE
$ErrorActionPreference = $prevEap
$helpOk = ($helpRc -eq 0)
$helpFirstLine = ($helpText -split "`n")[0].Trim()
if (-not $helpOk) {
    throw ('Smoke test failed: --help exit code ' + $helpRc + '; output: ' + $helpText)
}

$dest = Join-Path $here '..\..\src-tauri\bin\TgWsProxyHeadless.exe'
Copy-Item $exe $dest -Force
Write-Output ('Copied to src-tauri\bin\TgWsProxyHeadless.exe (help ok: ' + $helpOk + ')')

$commit = (Get-Content (Join-Path $here 'PINNED_COMMIT.txt') -Raw).Trim()
$report = [ordered]@{
    upstream        = 'Flowseal/tg-ws-proxy'
    tag             = 'v1.12.0'
    commit          = $commit
    sourceZipSha256 = '2d424bad2f348cc5b849e55a776e3653e6a9872e2b8d2ad5aebb5618e30b4b54'
    exe             = 'src-tauri/bin/TgWsProxyHeadless.exe'
    sha256          = (Get-FileHash $dest -Algorithm SHA256).Hash.ToLowerInvariant()
    sizeBytes       = (Get-Item $dest).Length
    helpOk          = [bool]$helpOk
    helpFirstLine   = $helpFirstLine
    pythonDeps      = $deps + $buildDeps
    builtAtUtc      = (Get-Date).ToUniversalTime().ToString('o')
}
$report | ConvertTo-Json | Set-Content (Join-Path $here 'report.json') -Encoding UTF8
