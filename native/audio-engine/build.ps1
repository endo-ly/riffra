# Build the native audio engine, run tests, and install sidecars and resources.
param(
    [ValidateSet('Debug', 'RelWithDebInfo', 'Release')]
    [string] $Configuration = 'Release',

    [string] $BuildDirectory = (Join-Path $PSScriptRoot 'build'),

    [string] $Generator = 'Visual Studio 17 2022',

    [string] $Architecture = 'x64',

    [switch] $SkipTests,

    [switch] $SidecarsOnly
)

$ErrorActionPreference = 'Stop'
$engineDir = $PSScriptRoot
$repoRoot = Split-Path -Parent (Split-Path -Parent $engineDir)

function Find-Executable {
    param([string]$Name, [string]$Fallback)
    $fromPath = Get-Command $Name -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
    if ($fromPath) { return $fromPath }
    if ($Fallback -and (Test-Path -LiteralPath $Fallback)) { return $Fallback }
    throw "$Name not found. Install CMake or add it to PATH."
}

$vsCMake = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$vsCtest = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\ctest.exe'

$cmake = Find-Executable -Name 'cmake' -Fallback $vsCMake
$ctest = Find-Executable -Name 'ctest' -Fallback $vsCtest

$buildDir = $BuildDirectory
$headlessDestination = if ($env:RIFFRA_HEADLESS_BINARIES_DESTINATION) {
    $env:RIFFRA_HEADLESS_BINARIES_DESTINATION
} elseif ($Configuration -in @('Debug', 'RelWithDebInfo')) {
    'target/debug'
} else {
    'target/release'
}
$headlessResourcesDestination = if ($env:RIFFRA_HEADLESS_RESOURCES_DESTINATION) {
    $env:RIFFRA_HEADLESS_RESOURCES_DESTINATION
} elseif ($Configuration -in @('Debug', 'RelWithDebInfo')) {
    'target/debug'
} else {
    'target/release'
}
# Use the configured generator. Visual Studio generators support -A for the
# target architecture; other generators select their architecture themselves.
$configureArgs = @(
    '-S', $engineDir,
    '-B', $buildDir,
    '-G', $Generator,
    "-DRIFFRA_HEADLESS_BINARIES_DESTINATION=$headlessDestination",
    "-DRIFFRA_HEADLESS_RESOURCES_DESTINATION=$headlessResourcesDestination"
)
if ($Generator -like 'Visual Studio *' -and $Architecture) {
    $configureArgs += @('-A', $Architecture)
}
if ($Generator -notlike 'Visual Studio *') {
    $configureArgs += "-DCMAKE_BUILD_TYPE=$Configuration"
}
if ($env:CMAKE_C_COMPILER_LAUNCHER) {
    $configureArgs += "-DCMAKE_C_COMPILER_LAUNCHER=$($env:CMAKE_C_COMPILER_LAUNCHER)"
}
if ($env:CMAKE_CXX_COMPILER_LAUNCHER) {
    $configureArgs += "-DCMAKE_CXX_COMPILER_LAUNCHER=$($env:CMAKE_CXX_COMPILER_LAUNCHER)"
}
if ($SkipTests) {
    $configureArgs += '-DBUILD_TESTING=OFF'
} else {
    $configureArgs += '-DBUILD_TESTING=ON'
}
& $cmake @configureArgs
if ($LASTEXITCODE -ne 0) { throw 'Native audio engine configuration failed.' }

$buildArgs = @('--build', $buildDir, '--config', $Configuration)
if ($SidecarsOnly) {
    $buildArgs += @('--target', 'riffra-runtime-sidecars')
}
$buildArgs += '--parallel'
if ($env:CMAKE_BUILD_PARALLEL_LEVEL) {
    $buildArgs += $env:CMAKE_BUILD_PARALLEL_LEVEL
}
& $cmake @buildArgs
if ($LASTEXITCODE -ne 0) { throw 'Native audio engine build failed.' }

if (-not $SkipTests) {
    $ctestArgs = @('--test-dir', $buildDir, '-C', $Configuration, '--output-on-failure')
    if ($env:CTEST_PARALLEL_LEVEL) {
        $ctestArgs += @('--parallel', $env:CTEST_PARALLEL_LEVEL)
    }
    if ($env:RIFFRA_RUN_SLOW_TESTS -ne '1') {
        $ctestArgs += @('-LE', 'slow')
    }
    & $ctest @ctestArgs
    if ($LASTEXITCODE -ne 0) { throw 'Native audio engine tests failed.' }
}

& $cmake --install $buildDir --prefix $repoRoot --component riffra-sidecars --config $Configuration
if ($LASTEXITCODE -ne 0) { throw 'Native audio engine install failed.' }

Write-Host "Audio engine built and installed to apps/desktop/src-tauri and $headlessDestination" -ForegroundColor Green
